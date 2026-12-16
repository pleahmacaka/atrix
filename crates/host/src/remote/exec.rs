use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use atrix_client::remote::Workspace;
use atrix_remote::Manager;
use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::OnceCell;
use tokio::sync::mpsc::unbounded_channel;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

use crate::lock;

struct Opened {
    room: String,
    workspace: Workspace,
    standin: PathBuf,
}

type Table = Arc<Mutex<HashMap<String, Opened>>>;

pub(super) struct Servers {
    manager: Arc<Manager>,
    table: Table,
    port: OnceCell<u16>,
}

impl Servers {
    pub(super) fn new(manager: Arc<Manager>) -> Self {
        Self {
            manager,
            table: Arc::default(),
            port: OnceCell::new(),
        }
    }

    pub(super) async fn open(
        &self,
        room: &str,
        workspace: &Workspace,
        standin: &Path,
    ) -> anyhow::Result<String> {
        let port = self.port.get_or_try_init(|| self.listen()).await?;
        let secret = uuid::Uuid::new_v4().simple().to_string();
        let opened = Opened {
            room: room.to_owned(),
            workspace: workspace.clone(),
            standin: standin.to_owned(),
        };
        lock(&self.table).insert(secret.clone(), opened);

        Ok(format!("ws://127.0.0.1:{port}/{secret}"))
    }

    pub(super) fn forget(&self, room: &str) {
        lock(&self.table).retain(|_, opened| opened.room != room);
    }

    async fn listen(&self) -> anyhow::Result<u16> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let manager = self.manager.clone();
        let table = self.table.clone();

        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                let (manager, table) = (manager.clone(), table.clone());
                tokio::spawn(async move {
                    if let Err(error) = serve(stream, &manager, &table).await {
                        log::warn!("exec server connection ended: {error:#}");
                    }
                });
            }
        });

        Ok(port)
    }
}

async fn serve(stream: TcpStream, manager: &Manager, table: &Table) -> anyhow::Result<()> {
    let mut secret = String::new();
    let ws =
        tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
            request
                .uri()
                .path()
                .trim_matches('/')
                .clone_into(&mut secret);
            Ok(response)
        })
        .await?;
    let (workspace, standin) = lock(table)
        .get(&secret)
        .map(|opened| (opened.workspace.clone(), opened.standin.clone()))
        .context("this exec server address is no longer valid")?;

    let (out, mut replies) = unbounded_channel();
    let exec = Arc::new(
        manager
            .exec(&workspace, &standin.to_string_lossy(), out)
            .await?,
    );
    let (mut sink, mut source) = ws.split();
    let ended = loop {
        tokio::select! {
            frame = source.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    let exec = exec.clone();
                    tokio::spawn(async move { exec.answer(&text).await });
                }
                Some(Ok(Message::Close(_))) | None => break Ok(()),
                Some(Err(error)) => break Err(error.into()),
                Some(Ok(_)) => {}
            },
            Some(reply) = replies.recv() => {
                if let Err(error) = sink.send(Message::text(reply)).await {
                    break Err(error.into());
                }
            }
        }
    };
    exec.close().await;

    ended
}
