use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use atrix_client::bot::CHANNELS;
use atrix_client::replica::{self, SHELVES, Shelf};
use atrix_client::{DENIED, FAILED};
use futures_util::StreamExt;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::ErrorResponse;
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::{Caller, Host, lock, reject};

const EVERY: Duration = Duration::from_secs(5);

const SYNC_LIMIT: Duration = Duration::from_secs(120);

pub(crate) struct Request {
    shelf: &'static Shelf,
    action: Action,
}

enum Action {
    Manifest,
    Read(String),
    Write(String, Option<String>),
    Save(String, String, Option<String>),
    Bury(String, String, i64),
    Mourn(String, i64),
}

impl Action {
    fn sends(&self) -> bool {
        matches!(self, Self::Write(..) | Self::Save(..))
    }

    fn buries(&self) -> bool {
        matches!(self, Self::Bury(..) | Self::Mourn(..))
    }
}

pub(crate) fn request(
    path: &str,
    params: &HashMap<String, String>,
) -> Result<Request, ErrorResponse> {
    let given = |name: &str| {
        params
            .get(name)
            .cloned()
            .ok_or_else(|| reject(StatusCode::BAD_REQUEST, &format!("{name} is required")))
    };
    let at = || {
        given("at")?
            .parse()
            .map_err(|_| reject(StatusCode::BAD_REQUEST, "at is a number"))
    };
    let shelf = replica::shelf(&given("shelf")?)
        .ok_or_else(|| reject(StatusCode::NOT_FOUND, "no such shelf"))?;
    let from = params.get("from").cloned();

    let action = match path {
        "replica" => Action::Manifest,
        "replica_read" => Action::Read(given("key")?),
        "replica_write" => Action::Write(given("key")?, from),
        "replica_save" => Action::Save(given("key")?, given("base")?, from),
        "replica_bury" => Action::Bury(given("key")?, given("id")?, at()?),
        "replica_mourn" => Action::Mourn(given("id")?, at()?),
        _ => return Err(reject(StatusCode::NOT_FOUND, "no such path")),
    };

    Ok(Request { shelf, action })
}

impl Host {
    pub(crate) async fn notes<S>(
        &self,
        request: Request,
        caller: Caller,
        ws: &mut WebSocketStream<S>,
    ) -> anyhow::Result<String>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        if !self.privileged(caller) {
            return Ok(DENIED.to_owned());
        }
        let root = (request.shelf.root)(&self.dir);
        let reaps = request.shelf.name == CHANNELS.name && request.action.buries();
        let sent = if request.action.sends() {
            loop {
                match ws.next().await {
                    Some(Ok(Message::Text(text))) => break Some(text.to_string()),
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => anyhow::bail!("the device left before sending the item"),
                }
            }
        } else {
            None
        };

        let answer = tokio::task::spawn_blocking(move || {
            answer(
                request.shelf,
                &root,
                request.action,
                sent.unwrap_or_default(),
            )
        })
        .await?;
        if reaps {
            self.reap_channels();
        }

        Ok(answer.unwrap_or_else(|error| format!("{FAILED}{error:#}")))
    }

    pub(crate) fn replicate(self: &Arc<Self>) {
        let host = self.clone();
        tokio::spawn(async move {
            loop {
                for shelf in SHELVES {
                    let root = (shelf.root)(&host.dir);
                    if !root.exists() {
                        continue;
                    }
                    if let Err(error) = (shelf.prepare)(&root) {
                        log::warn!("cannot prepare {}: {error:#}", shelf.name);
                        continue;
                    }
                    let peers = lock(&host.roster).others();
                    for peer in peers {
                        if !lock(&host.roster).trusted(peer.id) {
                            continue;
                        }
                        match tokio::time::timeout(SYNC_LIMIT, shelf.sync(&root, &peer)).await {
                            Ok(Ok(_)) => {}
                            Ok(Err(error)) => log::debug!(
                                "cannot sync {} with {}: {error:#}",
                                shelf.name,
                                peer.name
                            ),
                            Err(_) => {
                                log::warn!("{} did not sync {} in time", peer.name, shelf.name)
                            }
                        }
                    }
                    if shelf.name == CHANNELS.name {
                        host.reap_channels();
                    }
                }
                tokio::time::sleep(EVERY).await;
            }
        });
    }
}

fn answer(shelf: &Shelf, root: &Path, action: Action, sent: String) -> anyhow::Result<String> {
    Ok(match action {
        Action::Manifest => serde_json::to_string(&shelf.manifest(root))?,
        Action::Read(key) => shelf.read(root, &key)?,
        Action::Write(key, from) => shelf.write(root, &key, &sent, from.as_deref())?,
        Action::Save(key, base, from) => {
            replica::answer_saved(&shelf.save(root, &key, &sent, &base, from.as_deref())?)
        }
        Action::Bury(key, id, at) => {
            shelf.bury(root, &key, &id, at)?;
            "ok".to_owned()
        }
        Action::Mourn(id, at) => {
            replica::mourn(root, &id, at)?;
            "ok".to_owned()
        }
    })
}
