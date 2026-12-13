use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_client_protocol::v1::schema::{
    ContentBlock, EmbeddedResource, EmbeddedResourceResource, ImageContent, ResourceLink,
    TextResourceContents,
};
use anyhow::Context as _;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, ThemeStyled, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClipboardEntry, ClipboardItem, Context, ExternalPaths, Image, ImageFormat,
    ObjectFit, PathPromptOptions, SharedString, Window, div, img, px, rems,
};
use serde::{Deserialize, Serialize};

use super::Chat;
use crate::motion;
use crate::pop::{self, Pop};
use crate::style::Palette;

const ATTACHMENT_LIMIT: u64 = 20 * 1024 * 1024;

const PREVIEW: f32 = 320.;

#[derive(Clone, Serialize, Deserialize)]
pub struct Attachment {
    id: usize,
    tag: String,
    name: String,
    pub block: ContentBlock,
    #[serde(skip)]
    preview: Option<Arc<Image>>,
}

impl Attachment {
    fn new(id: usize, tag: String, name: String, block: ContentBlock) -> Self {
        let preview = preview(&block);
        Self {
            id,
            tag,
            name,
            block,
            preview,
        }
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn revive(self) -> Self {
        Self::new(self.id, self.tag, self.name, self.block)
    }
}

pub enum Source {
    File(PathBuf),
    Image(Image),
}

impl Source {
    fn kind(&self) -> &'static str {
        match self {
            Source::File(path) if image_mime(path).is_none() => "file",
            _ => "image",
        }
    }

    fn load(self) -> anyhow::Result<(String, ContentBlock)> {
        match self {
            Source::File(path) => file(&path).with_context(|| path.display().to_string()),
            Source::Image(clip) => pasted(clip),
        }
    }
}

impl Chat {
    pub(super) fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });

        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.attach(paths.into_iter().map(Source::File).collect(), window, cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn paste(
        &mut self,
        clipboard: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut text = "";
        let mut image = None;
        let mut paths = Vec::new();
        for entry in clipboard.entries() {
            match entry {
                ClipboardEntry::String(string) => text = string.text().trim(),
                ClipboardEntry::Image(found) => image = Some(found),
                ClipboardEntry::ExternalPaths(found) => paths = files(found),
            }
        }

        // screenshot tools put the saved file's path beside the pixels; apps like Excel put real text
        let sources = match image {
            Some(image) if text.is_empty() || Path::new(text).is_absolute() => {
                vec![Source::Image(image.clone())]
            }
            _ if !paths.is_empty() => paths,
            _ => return false,
        };

        let tags = self.attach(sources, window, cx).join(" ");
        self.input
            .update(cx, |input, cx| input.replace(tags, window, cx));
        true
    }

    pub(super) fn attach(
        &mut self,
        sources: Vec<Source>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        let pending = sources
            .into_iter()
            .map(|source| {
                self.numbered += 1;
                let tag = format!("[#{} {}]", self.numbered, source.kind());
                (self.numbered, tag, source)
            })
            .collect::<Vec<_>>();
        let tags = pending.iter().map(|(_, tag, _)| tag.clone()).collect();

        let loaded = cx.background_spawn(async move {
            pending
                .into_iter()
                .map(|(id, tag, source)| {
                    let loaded = source.load();
                    if let Err(error) = &loaded {
                        log::warn!("cannot attach: {error:#}");
                    }
                    let loaded =
                        loaded.map(|(name, block)| Attachment::new(id, tag.clone(), name, block));
                    (tag, loaded)
                })
                .collect::<Vec<_>>()
        });

        cx.spawn_in(window, async move |this, cx| {
            let loaded = loaded.await;
            let _ = this.update_in(cx, |this, window, cx| {
                for (tag, loaded) in loaded {
                    match loaded {
                        Ok(attachment) => this.attachments.push(attachment),
                        Err(_) => this.untag(&tag, window, cx),
                    }
                }
                this.keep(cx);
                cx.notify();
            });
        })
        .detach();

        tags
    }

    fn detach(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(n) = self.attachments.iter().position(|a| a.id == id) {
            let removed = self.attachments.remove(n);
            self.untag(&removed.tag, window, cx);
        }
        self.keep(cx);
        cx.notify();
    }

    fn untag(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        if text.contains(tag) {
            let text = text.replace(tag, "");
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    pub(super) fn render_chips(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let row = motion::presence(
            "chip-row",
            (!self.attachments.is_empty()).then_some(()),
            window,
            cx,
        );
        let chips: Vec<_> = motion::presence_list(
            "chips",
            self.attachments
                .iter()
                .map(|attachment| {
                    let chip = Chip {
                        id: attachment.id,
                        name: attachment.name.clone().into(),
                        preview: attachment.preview.clone(),
                    };
                    (attachment.id, chip)
                })
                .collect(),
            window,
            cx,
        )
        .iter()
        .map(|phase| motion::show(phase, chip(&phase.value, palette, cx)))
        .collect();

        row.first()
            .map(|phase| motion::row(phase, h_flex().flex_wrap().gap_2().pb_3().children(chips)))
    }
}

#[derive(Clone)]
struct Chip {
    id: usize,
    name: SharedString,
    preview: Option<Arc<Image>>,
}

fn chip(chip: &Chip, palette: &Palette, cx: &Context<Chat>) -> impl IntoElement {
    let id = chip.id;
    let label = h_flex()
        .gap_1p5()
        .text_sm()
        .child(match &chip.preview {
            Some(image) => img(image.clone())
                .size(rems(1.))
                .rounded_sm()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => Icon::new(IconName::Paperclip)
                .size_3p5()
                .text_color(palette.muted)
                .into_any_element(),
        })
        .child(
            div()
                .text_color(palette.muted)
                .child(SharedString::from(format!("#{id}"))),
        )
        .child(div().max_w(rems(14.)).truncate().child(chip.name.clone()));
    let label = match &chip.preview {
        Some(image) => {
            let image = image.clone();
            Pop::new(
                SharedString::from(format!("preview-{id}")),
                Button::new(("preview", id))
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
                    .child(label),
                pop::above,
                move |_, _, cx| {
                    div()
                        .p_1()
                        .popover_style(cx)
                        .child(
                            img(image.clone())
                                .max_w(px(PREVIEW))
                                .max_h(px(PREVIEW))
                                .rounded_md()
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                },
            )
            .into_any_element()
        }
        None => label.pl_1().into_any_element(),
    };

    h_flex()
        .gap_0p5()
        .pl_1()
        .pr_1()
        .py_0p5()
        .rounded_md()
        .bg(palette.bubble)
        .child(label)
        .child(
            Button::new(("detach", id))
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::X))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.detach(id, window, cx))),
        )
}

fn preview(block: &ContentBlock) -> Option<Arc<Image>> {
    let ContentBlock::Image(image) = block else {
        return None;
    };
    let format = ImageFormat::from_mime_type(&image.mime_type)?;
    let bytes = STANDARD.decode(&image.data).ok()?;

    Some(Arc::new(Image::from_bytes(format, bytes)))
}

pub fn files(paths: &ExternalPaths) -> Vec<Source> {
    paths.paths().iter().cloned().map(Source::File).collect()
}

fn image_mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn file(path: &Path) -> anyhow::Result<(String, ContentBlock)> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    anyhow::ensure!(
        std::fs::metadata(path)?.len() <= ATTACHMENT_LIMIT,
        "larger than {ATTACHMENT_LIMIT} bytes"
    );
    let bytes = std::fs::read(path)?;
    let uri = format!(
        "file:///{}",
        path.display()
            .to_string()
            .replace('\\', "/")
            .trim_start_matches('/')
    );

    let block = match image_mime(path) {
        Some(mime) => ContentBlock::Image(ImageContent::new(STANDARD.encode(&bytes), mime)),
        None => match String::from_utf8(bytes) {
            Ok(text) => ContentBlock::Resource(EmbeddedResource::new(
                EmbeddedResourceResource::TextResourceContents(TextResourceContents::new(
                    text, uri,
                )),
            )),
            Err(_) => ContentBlock::ResourceLink(ResourceLink::new(name.clone(), uri)),
        },
    };

    Ok((name, block))
}

fn pasted(clip: Image) -> anyhow::Result<(String, ContentBlock)> {
    let (bytes, format) = match clip.format {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Webp => {
            (clip.bytes, clip.format)
        }
        _ => {
            let mut png = Vec::new();
            image::load_from_memory(&clip.bytes)?
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
            (png, ImageFormat::Png)
        }
    };
    let block = ContentBlock::Image(ImageContent::new(
        STANDARD.encode(&bytes),
        format.mime_type(),
    ));

    Ok((format!("image.{}", format.extension()), block))
}
