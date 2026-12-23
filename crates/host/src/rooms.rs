use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use acp_room::event::{Down, Event, Participant};
use acp_room::link;
use anyhow::Context;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::OwnedMutexGuard;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use crate::lock;

const LEAVE: Duration = Duration::from_secs(5);

const JOIN: Duration = Duration::from_secs(10);

// a room server never frees a room, so every session gets its own and drops it on close
#[derive(Default)]
pub(crate) struct Rooms(Mutex<HashMap<String, (String, JoinHandle<()>)>>);

impl Rooms {
    pub fn known(&self, room: &str) -> Option<String> {
        lock(&self.0).get(room).map(|(url, _)| url.clone())
    }

    pub async fn open(&self, room: &str) -> anyhow::Result<String> {
        if let Some(url) = self.known(room) {
            return Ok(url);
        }

        let listener = listen().await?;
        let url = link::room_url(&format!("ws://{}", listener.local_addr()?), room);
        let server = tokio::spawn(async move {
            if let Err(error) = acp_room::serve::serve(listener, None).await {
                log::error!("room server stopped: {error:#}");
            }
        });
        lock(&self.0).insert(room.to_owned(), (url.clone(), server));

        // the first frame proves that the room exists, a replay request before that gets a 404
        let (mut created, _) = tokio_tungstenite::connect_async(&url).await?;
        created.next().await.context("the room did not open")??;

        Ok(url)
    }

    pub async fn joined(&self, room: &str) -> anyhow::Result<()> {
        let url = self.known(room).context("the room is closed")?;
        let (_room, mut down) = link::open(&url, None).await?;
        let joined = async {
            while let Some(frame) = down.recv().await {
                let here = match frame {
                    Down::Hello { present, .. } => present.iter().any(is_agent),
                    Down::Envelope(envelope) => {
                        matches!(&envelope.event, Event::Join { who } if is_agent(who))
                    }
                    Down::Joined { .. } => false,
                };
                if here {
                    break;
                }
            }
        };

        Ok(tokio::time::timeout(JOIN, joined).await?)
    }

    pub fn close(&self, room: &str) {
        if let Some((_, server)) = lock(&self.0).remove(room) {
            server.abort();
        }
    }
}

// a room server lists its room to anyone, so web pages must not find it by scanning 127.0.0.1
async fn listen() -> std::io::Result<TcpListener> {
    if cfg!(any(windows, target_os = "linux")) {
        let [a, b, c, ..] = uuid::Uuid::new_v4().into_bytes();
        let hidden = Ipv4Addr::new(127, a, b, c.clamp(2, 254));
        if let Ok(listener) = TcpListener::bind((hidden, 0)).await {
            return Ok(listener);
        }
    }

    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await
}

fn is_agent(who: &Participant) -> bool {
    matches!(who, Participant::Agent(_))
}

pub(crate) async fn say(
    url: &str,
    harness: &str,
    events: impl Iterator<Item = Event>,
) -> anyhow::Result<()> {
    // a room link would reconnect and join again after the leave, so this talks to the room directly
    let (mut room, _) = tokio_tungstenite::connect_async(url).await?;
    let who = Participant::Agent(harness.to_owned());
    let events = std::iter::once(Event::Join { who: who.clone() })
        .chain(events)
        .chain([Event::Leave { who }]);
    for event in events {
        room.send(Message::text(serde_json::to_string(&event)?))
            .await?;
    }
    let left = async { while let Some(Ok(_)) = room.next().await {} };
    tokio::time::timeout(LEAVE, left).await?;

    Ok(())
}

#[derive(Default)]
pub(crate) struct Gates(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl Gates {
    pub async fn enter(&self, name: String) -> OwnedMutexGuard<()> {
        let gate = {
            let mut gates = lock(&self.0);
            gates.retain(|_, gate| Arc::strong_count(gate) > 1);

            gates.entry(name).or_default().clone()
        };

        gate.lock_owned().await
    }
}
