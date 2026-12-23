use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol::v1::schema::{
    AudioContent, BlobResourceContents, ContentBlock, EmbeddedResource, EmbeddedResourceResource,
    ImageContent, ResourceLink, SessionUpdate, TextResourceContents, ToolCallContent,
    ToolCallLocation,
};
use atrix_client::acp_room::event::{Down, Event, Participant};
use atrix_client::assets::{Accepts, mime};
use atrix_client::history::{Log, SessionUri, settle};
use atrix_client::{Remote, SessionEntry};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock as Content, ResourceContents};
use rmcp::schemars::{self, JsonSchema};
use rmcp::{tool, tool_router};
use serde::Deserialize;

use super::{Atrix, SessionArgs, entry, fail, json, room};

const IMAGE_SIDE: u32 = 1568;

const IMAGE_BYTES: usize = 1 << 20;

const TEXT_MAX: usize = 50_000;

const BLOB_MAX: usize = 2 << 20;

const NOT_IN_CHANNEL: &str =
    "Saving works only from a Bot channel; ask from a Bot channel or fetch it without save.";

#[derive(Deserialize, JsonSchema)]
struct AssetArgs {
    #[schemars(
        description = "Asset ref from list_session_assets, like atrix://session/<device id>/<harness>/<session id>#<asset id>."
    )]
    asset: String,
    #[schemars(
        description = "Also save the original file into this Bot channel's folder and return its path."
    )]
    save: Option<bool>,
}

#[derive(Clone)]
enum Source {
    Media(String),
    Text(String, String),
    Blob(String, String),
    File(String),
}

pub(super) type Scanned = Option<(String, Vec<Asset>)>;

#[derive(Clone)]
pub(super) struct Asset {
    id: String,
    turn: usize,
    from: &'static str,
    kind: &'static str,
    name: String,
    mime: Option<String>,
    size: Option<u64>,
    source: Source,
}

struct Loaded {
    bytes: Vec<u8>,
    name: String,
    mime: Option<String>,
    uri: String,
    path: Option<String>,
}

#[derive(Default)]
struct Scan {
    found: Vec<Asset>,
    seen: HashSet<String>,
    turns: usize,
    user: bool,
}

impl Scan {
    fn frame(&mut self, frame: &Down) {
        let Down::Envelope(envelope) = frame else {
            return;
        };

        match &envelope.event {
            Event::Message {
                from: Participant::Human(_),
                content,
            } => {
                self.turns += 1;
                self.user = true;
                content.iter().for_each(|block| self.block(block));
            }
            Event::Message { content, .. } => {
                self.agent();
                content.iter().for_each(|block| self.block(block));
            }
            Event::History { updates, .. } => updates.iter().for_each(|update| self.update(update)),
            Event::AgentUpdate { update, .. } => self.update(update),
            _ => {}
        }
    }

    fn update(&mut self, update: &SessionUpdate) {
        match update {
            SessionUpdate::UserMessageChunk(chunk) => {
                if !self.user {
                    self.turns += 1;
                    self.user = true;
                }
                self.block(&chunk.content);
            }
            SessionUpdate::AgentMessageChunk(chunk) => {
                self.agent();
                self.block(&chunk.content);
            }
            SessionUpdate::ToolCall(call) => {
                self.agent();
                self.tool(&call.content, &call.locations);
            }
            SessionUpdate::ToolCallUpdate(call) => {
                self.agent();
                let content = call.fields.content.as_deref().unwrap_or_default();
                let locations = call.fields.locations.as_deref().unwrap_or_default();
                self.tool(content, locations);
            }
            _ => {}
        }
    }

    fn agent(&mut self) {
        self.turns = self.turns.max(1);
        self.user = false;
    }

    fn tool(&mut self, content: &[ToolCallContent], locations: &[ToolCallLocation]) {
        for part in content {
            match part {
                ToolCallContent::Content(content) => self.block(&content.content),
                ToolCallContent::Diff(diff) => self.file(&diff.path, None, None),
                _ => {}
            }
        }

        for location in locations {
            self.file(&location.path, None, None);
        }
    }

    fn block(&mut self, block: &ContentBlock) {
        match block {
            ContentBlock::Image(image) => {
                let name = image
                    .uri
                    .as_deref()
                    .and_then(file_name)
                    .unwrap_or_else(|| format!("image.{}", extension(&image.mime_type)));
                self.push(
                    "image",
                    name,
                    Some(image.mime_type.clone()),
                    Some(decoded(&image.data)),
                    Source::Media(image.data.clone()),
                );
            }
            ContentBlock::Audio(audio) => self.push(
                "audio",
                format!("audio.{}", extension(&audio.mime_type)),
                Some(audio.mime_type.clone()),
                Some(decoded(&audio.data)),
                Source::Media(audio.data.clone()),
            ),
            ContentBlock::ResourceLink(link) => {
                if let Some(path) = file_path(&link.uri) {
                    let size = link.size.and_then(|size| u64::try_from(size).ok());
                    self.file(Path::new(&path), link.mime_type.clone(), size);
                }
            }
            ContentBlock::Resource(embedded) => self.resource(&embedded.resource),
            _ => {}
        }
    }

    fn resource(&mut self, resource: &EmbeddedResourceResource) {
        match resource {
            EmbeddedResourceResource::TextResourceContents(text) => self.push(
                "resource",
                file_name(&text.uri).unwrap_or_else(|| "resource.txt".to_owned()),
                Some(
                    text.mime_type
                        .clone()
                        .unwrap_or_else(|| "text/plain".to_owned()),
                ),
                Some(text.text.len() as u64),
                Source::Text(text.uri.clone(), text.text.clone()),
            ),
            EmbeddedResourceResource::BlobResourceContents(blob) => self.push(
                "resource",
                file_name(&blob.uri).unwrap_or_else(|| "resource.bin".to_owned()),
                blob.mime_type.clone(),
                Some(decoded(&blob.blob)),
                Source::Blob(blob.uri.clone(), blob.blob.clone()),
            ),
            _ => {}
        }
    }

    fn file(&mut self, path: &Path, mime_type: Option<String>, size: Option<u64>) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mime_type = mime_type.or_else(|| mime(path).map(str::to_owned));
        let path = path.to_string_lossy().into_owned();

        self.push("file", name, mime_type, size, Source::File(path));
    }

    fn push(
        &mut self,
        kind: &'static str,
        name: String,
        mime_type: Option<String>,
        size: Option<u64>,
        source: Source,
    ) {
        let id = identify(kind, &source);
        if !self.seen.insert(id.clone()) {
            return;
        }

        self.found.push(Asset {
            id,
            turn: self.turns.saturating_sub(1),
            from: if self.user { "user" } else { "agent" },
            kind,
            name,
            mime: mime_type,
            size,
            source,
        });
    }
}

impl Asset {
    fn describe(&self, session: &str) -> serde_json::Value {
        let path = match &self.source {
            Source::File(path) => Some(path.clone()),
            _ => None,
        };

        serde_json::json!({
            "ref": format!("{session}#{}", self.id),
            "id": self.id,
            "turn": self.turn,
            "from": self.from,
            "kind": self.kind,
            "name": self.name,
            "mime": self.mime,
            "size": self.size,
            "path": path,
        })
    }
}

#[tool_router(router = asset_router, vis = "pub(super)")]
impl Atrix {
    #[tool(
        description = "List the images and files in a session's transcript, by uri or by device, harness and id: pasted images, embedded files, and files the agent read, wrote or showed. Each asset has a `ref` for get_session_asset and send_message, its turn, sender, kind, mime type, size, name and path."
    )]
    async fn list_session_assets(
        &self,
        Parameters(args): Parameters<SessionArgs>,
    ) -> Result<String, String> {
        let (remote, session) = self.locate(args).await?;
        let found = self.assets(&remote, &session).await?;
        let uri = session_uri(&remote, &session);
        let listed: Vec<_> = found.iter().map(|asset| asset.describe(&uri)).collect();

        json(&serde_json::json!({
            "session": uri,
            "assets": listed,
        }))
    }

    #[tool(
        description = "Fetch one asset by its ref from list_session_assets: images come back as images, downscaled when large; text files as text; other files as an embedded blob. With save, also stores the original in this Bot channel's folder."
    )]
    async fn get_session_asset(
        &self,
        Parameters(args): Parameters<AssetArgs>,
    ) -> Result<CallToolResult, String> {
        let (remote, session, asset) = self.resolve(&args.asset).await?;
        let loaded = self.load(&remote, &session, &asset).await?;
        let mut info = asset.describe(&session_uri(&remote, &session));
        info["size"] = loaded.bytes.len().into();
        info["path"] = loaded.path.clone().into();

        if args.save.unwrap_or(false) {
            let saved = self.save(&loaded, &asset.id).await?;
            info["saved"] = saved.to_string_lossy().into_owned().into();
        }

        let content = match present(&loaded) {
            Ok((content, note)) => {
                if let Some(note) = note {
                    info["note"] = note.into();
                }
                Some(content)
            }
            Err(_) if info.get("saved").is_some() => None,
            Err(error) => return Err(error),
        };

        let mut blocks = vec![Content::text(json(&info)?)];
        blocks.extend(content);

        Ok(CallToolResult::success(blocks))
    }
}

impl Atrix {
    pub(super) async fn forward(
        &self,
        target: &Remote,
        session: &SessionEntry,
        refs: &[String],
    ) -> Result<Vec<ContentBlock>, String> {
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let accepts = target
            .accepts(&session.harness)
            .await
            .map_err(fail("check the harness with list_harnesses"))?;

        let mut blocks = Vec::new();
        for asset in refs {
            let (remote, origin, asset) = self.resolve(asset).await?;
            let loaded = self.load(&remote, &origin, &asset).await?;
            let local = remote.id == target.id;
            blocks.push(attachment(loaded, accepts, local)?);
        }

        Ok(blocks)
    }

    async fn assets(&self, remote: &Remote, session: &SessionEntry) -> Result<Vec<Asset>, String> {
        let frames = frames(remote, session, self.attach())
            .await
            .map_err(fail("check the session with get_session"))?;
        let mut scan = Scan::default();
        frames.iter().for_each(|frame| scan.frame(frame));
        *self.scanned() = Some((session_uri(remote, session), scan.found.clone()));

        Ok(scan.found)
    }

    fn scanned(&self) -> MutexGuard<'_, Scanned> {
        self.scanned.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn known(&self, session: &str, id: &str) -> Option<Asset> {
        let scanned = self.scanned();
        let (_, assets) = scanned.as_ref().filter(|(of, _)| of == session)?;

        assets.iter().find(|asset| asset.id == id).cloned()
    }

    async fn resolve(&self, asset: &str) -> Result<(Remote, SessionEntry, Asset), String> {
        let invalid = || {
            format!(
                "{asset} is not an asset ref; pass a `ref` from list_session_assets, like atrix://session/<device id>/<harness>/<session id>#<asset id>."
            )
        };
        let (session, id) = asset.trim().rsplit_once('#').ok_or_else(invalid)?;
        let at = SessionUri::parse(session).ok_or_else(invalid)?;
        let remote = self.device(Some(&at.device)).await?;
        let session = entry(at.harness, at.id);
        if let Some(known) = self.known(&session_uri(&remote, &session), id) {
            return Ok((remote, session, known));
        }

        let found = self
            .assets(&remote, &session)
            .await?
            .into_iter()
            .find(|asset| asset.id == id)
            .ok_or_else(|| {
                format!("The session has no asset {id}; list them with list_session_assets.")
            })?;

        Ok((remote, session, found))
    }

    async fn load(
        &self,
        remote: &Remote,
        session: &SessionEntry,
        asset: &Asset,
    ) -> Result<Loaded, String> {
        let undecodable = |_| "The asset's data is damaged; fetch another asset.".to_owned();
        let base = |bytes: Vec<u8>, uri: String| Loaded {
            bytes,
            name: asset.name.clone(),
            mime: asset.mime.clone(),
            uri,
            path: None,
        };
        let own_uri = format!("{}#{}", session_uri(remote, session), asset.id);

        Ok(match &asset.source {
            Source::Media(data) => base(STANDARD.decode(data).map_err(undecodable)?, own_uri),
            Source::Text(uri, text) => base(text.clone().into_bytes(), uri.clone()),
            Source::Blob(uri, blob) => {
                base(STANDARD.decode(blob).map_err(undecodable)?, uri.clone())
            }
            Source::File(path) => {
                let file = remote.asset(session, path).await.map_err(fail(
                    "pick another asset, or check the device with list_devices",
                ))?;
                Loaded {
                    bytes: STANDARD.decode(&file.data).map_err(undecodable)?,
                    name: file.name,
                    mime: file.mime.or_else(|| asset.mime.clone()),
                    uri: file_uri(&file.path),
                    path: Some(file.path),
                }
            }
        })
    }

    async fn save(&self, loaded: &Loaded, id: &str) -> Result<PathBuf, String> {
        let folder = self.channel_folder().await?;
        let name = Path::new(&loaded.name)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("asset-{id}"));
        let mut path = folder.join(&name);
        if path.exists() {
            path = folder.join(format!("{id}-{name}"));
        }

        std::fs::write(&path, &loaded.bytes).map_err(|error| {
            format!("Cannot save the asset ({error}); check the channel folder.")
        })?;

        Ok(path)
    }

    async fn channel_folder(&self) -> Result<PathBuf, String> {
        let room = std::env::var("ATRIX_ROOM").map_err(|_| NOT_IN_CHANNEL.to_owned())?;
        let (harness, id) = self
            .host
            .room(&room)
            .await
            .map_err(fail("check that Atrix is running"))?
            .ok_or_else(|| NOT_IN_CHANNEL.to_owned())?;
        let session = self.find(&self.host, &harness, &id).await?;

        atrix_client::bot::channel_of(&self.home, &session.cwd)
            .map(|channel| atrix_client::bot::folder(&self.home, &channel))
            .filter(|folder| folder.is_dir())
            .ok_or_else(|| NOT_IN_CHANNEL.to_owned())
    }
}

async fn frames(
    remote: &Remote,
    session: &SessionEntry,
    mcp: Option<bool>,
) -> anyhow::Result<Vec<Down>> {
    let borrowed = room::borrowed(remote, session).await;
    let (_room, mut down) = remote.watch(session, mcp).await?;
    let (tee, mut teed) = tokio::sync::mpsc::unbounded_channel();
    let seen = Arc::new(Mutex::new(Vec::new()));

    let copied = seen.clone();
    let copy = tokio::spawn(async move {
        while let Some(frame) = down.recv().await {
            copied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(frame.clone());
            if tee.send(frame).is_err() {
                break;
            }
        }
    });
    let mut log = Log::default();
    settle(&mut teed, &mut log).await;
    copy.abort();
    if borrowed {
        room::give_back(remote, session, &log).await;
    }

    let frames = std::mem::take(&mut *seen.lock().unwrap_or_else(PoisonError::into_inner));

    Ok(frames)
}

fn present(loaded: &Loaded) -> Result<(Content, Option<String>), String> {
    let mime_type = loaded.mime.clone().unwrap_or_default();

    if mime_type.starts_with("image/") {
        let (bytes, mime_type, note) = fit(&loaded.bytes, &mime_type)?;
        return Ok((Content::image(STANDARD.encode(bytes), mime_type), note));
    }

    if let Ok(text) = std::str::from_utf8(&loaded.bytes) {
        let cut: String = text.chars().take(TEXT_MAX).collect();
        let note = (cut.len() < text.len())
            .then(|| format!("Cut to the first {TEXT_MAX} characters; save it to read the rest."));
        return Ok((Content::text(cut), note));
    }

    if loaded.bytes.len() > BLOB_MAX {
        return Err(format!(
            "The file is larger than {} MiB to return here; pass save: true and use it from the channel folder.",
            BLOB_MAX >> 20
        ));
    }
    let blob = ResourceContents::blob(STANDARD.encode(&loaded.bytes), loaded.uri.clone())
        .with_mime_type(if mime_type.is_empty() {
            "application/octet-stream".to_owned()
        } else {
            mime_type
        });

    Ok((Content::resource(blob), None))
}

fn fit(bytes: &[u8], mime_type: &str) -> Result<(Vec<u8>, String, Option<String>), String> {
    let Ok(image) = image::load_from_memory(bytes) else {
        if bytes.len() <= IMAGE_BYTES {
            return Ok((bytes.to_vec(), mime_type.to_owned(), None));
        }
        return Err(format!(
            "The image is larger than {} MiB and cannot be downscaled; pass save: true and use it from the channel folder.",
            IMAGE_BYTES >> 20
        ));
    };
    let (width, height) = (image.width(), image.height());
    if bytes.len() <= IMAGE_BYTES && width.max(height) <= IMAGE_SIDE {
        return Ok((bytes.to_vec(), mime_type.to_owned(), None));
    }

    let scaled = if width.max(height) > IMAGE_SIDE {
        image.resize(IMAGE_SIDE, IMAGE_SIDE, FilterType::Triangle)
    } else {
        image
    };
    let mut out = Vec::new();
    let encoded = if scaled.color().has_alpha() {
        scaled
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .map(|()| "image/png")
    } else {
        scaled
            .to_rgb8()
            .write_with_encoder(JpegEncoder::new_with_quality(&mut out, 85))
            .map(|()| "image/jpeg")
    };
    let encoded = encoded
        .map_err(|error| format!("Cannot shrink the image ({error}); save it and use the file."))?;
    let note = format!(
        "Downscaled from {width}x{height} ({} bytes) to {}x{} ({} bytes).",
        bytes.len(),
        scaled.width(),
        scaled.height(),
        out.len()
    );

    Ok((out, encoded.to_owned(), Some(note)))
}

fn attachment(loaded: Loaded, accepts: Accepts, local: bool) -> Result<ContentBlock, String> {
    let mime_type = loaded.mime.clone().unwrap_or_default();
    let link = || {
        loaded
            .path
            .as_ref()
            .filter(|_| local)
            .map(|_| ContentBlock::ResourceLink(ResourceLink::new(&loaded.name, &loaded.uri)))
    };

    if mime_type.starts_with("image/") {
        if !accepts.image {
            return Err(format!(
                "That agent does not accept images, so {} cannot go along; send it to an agent that does or describe it in text.",
                loaded.name
            ));
        }
        let (bytes, mime_type, _) = fit(&loaded.bytes, &mime_type)?;
        return Ok(ContentBlock::Image(ImageContent::new(
            STANDARD.encode(bytes),
            mime_type,
        )));
    }

    if mime_type.starts_with("audio/") && accepts.audio {
        return Ok(ContentBlock::Audio(AudioContent::new(
            STANDARD.encode(&loaded.bytes),
            mime_type,
        )));
    }

    if accepts.embedded && loaded.bytes.len() <= BLOB_MAX {
        let resource = match String::from_utf8(loaded.bytes.clone()) {
            Ok(text) => EmbeddedResourceResource::TextResourceContents(
                TextResourceContents::new(text, &loaded.uri).mime_type(loaded.mime.clone()),
            ),
            Err(_) => EmbeddedResourceResource::BlobResourceContents(
                BlobResourceContents::new(STANDARD.encode(&loaded.bytes), &loaded.uri)
                    .mime_type(loaded.mime.clone()),
            ),
        };
        return Ok(ContentBlock::Resource(EmbeddedResource::new(resource)));
    }

    link().ok_or_else(|| {
        format!(
            "That agent cannot take {} as an attachment; save it with get_session_asset and point the agent to the file on its device.",
            loaded.name
        )
    })
}

fn session_uri(remote: &Remote, session: &SessionEntry) -> String {
    SessionUri {
        device: remote.id.to_string(),
        harness: session.harness.clone(),
        id: session.id.clone(),
    }
    .to_string()
}

fn identify(kind: &str, source: &Source) -> String {
    let mut hasher = DefaultHasher::new();
    kind.hash(&mut hasher);
    match source {
        Source::Media(data) => data.hash(&mut hasher),
        Source::Text(uri, text) => (uri, text).hash(&mut hasher),
        Source::Blob(uri, blob) => (uri, blob).hash(&mut hasher),
        Source::File(path) => path.hash(&mut hasher),
    }

    format!("{:012x}", hasher.finish() >> 16)
}

fn decoded(data: &str) -> u64 {
    (data.trim_end_matches('=').len() * 3 / 4) as u64
}

fn extension(mime_type: &str) -> &str {
    match mime_type.rsplit_once('/') {
        Some((_, "jpeg")) => "jpg",
        Some((_, "svg+xml")) => "svg",
        Some((_, "mpeg")) => "mp3",
        Some((_, subtype)) => subtype,
        None => "bin",
    }
}

fn file_name(uri: &str) -> Option<String> {
    let name = uri.rsplit(['/', '\\']).next()?;

    (!name.is_empty() && !uri.starts_with("data:")).then(|| name.to_owned())
}

fn file_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let drive = rest.get(1..3).is_some_and(|part| part.ends_with(':'));
    let path = if rest.starts_with('/') && drive {
        &rest[1..]
    } else {
        rest
    };

    Some(path.to_owned())
}

fn file_uri(path: &str) -> String {
    format!(
        "file:///{}",
        path.replace('\\', "/").trim_start_matches('/')
    )
}
