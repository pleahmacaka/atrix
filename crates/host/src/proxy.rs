use futures_util::{FutureExt, SinkExt, StreamExt};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::Message;

use crate::{Host, Key, lock};

const BATCH: usize = 256;

const HELLO: &str = "{\"type\":\"hello\"";

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Kind {
    Message,
    Configure,
    #[serde(other)]
    Other,
}

fn stirs(frame: &str) -> bool {
    matches!(
        serde_json::from_str(frame),
        Ok(Kind::Message | Kind::Configure)
    )
}

pub async fn proxy<S: AsyncRead + AsyncWrite + Unpin>(
    client: tokio_tungstenite::WebSocketStream<S>,
    host: &Host,
    key: &Key,
    room: &str,
    since: Option<u64>,
) -> anyhow::Result<()> {
    let mut url = room.to_owned();
    if let Some(seq) = since {
        url.push_str(&format!("?since={seq}"));
    }

    let (upstream, _) = tokio_tungstenite::connect_async(url).await?;
    let (mut client_tx, mut client_rx) = client.split();
    let (mut room_tx, mut room_rx) = upstream.split();
    if since == Some(0) {
        let mut frames = Vec::new();
        while let Some(message) = room_rx.next().await {
            let Message::Text(text) = message? else {
                continue;
            };
            lock(&host.chosen).observe(&key.0, &key.1, &text);
            let caught_up = text.starts_with(HELLO);
            frames.push(text);
            if caught_up {
                break;
            }
        }
        for frame in host.mend(key, frames).await {
            client_tx.feed(Message::Text(frame)).await?;
        }
        client_tx.flush().await?;
    }

    loop {
        tokio::select! {
            message = client_rx.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    let failed = match stirs(&text) {
                        true => host.rouse(key).await.err(),
                        false => None,
                    };
                    room_tx.send(Message::Text(text)).await?;
                    if let Some(error) = failed {
                        log::warn!("cannot start {} session {}: {error:#}", key.0, key.1);
                        host.tell(key, &error).await;
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            message = room_rx.next() => {
                let mut next = Some(message);
                let mut fed = 0;
                let mut ended = false;
                while let Some(message) = next.take() {
                    match message {
                        Some(Ok(Message::Text(text))) => {
                            lock(&host.chosen).observe(&key.0, &key.1, &text);
                            client_tx.feed(Message::Text(text)).await?;
                            fed += 1;
                        }
                        Some(Ok(Message::Close(_)) | Err(_)) | None => {
                            ended = true;
                            break;
                        }
                        Some(Ok(_)) => {}
                    }
                    if fed < BATCH {
                        next = room_rx.next().now_or_never();
                    }
                }
                client_tx.flush().await?;
                if ended {
                    break;
                }
            }
        }
    }

    let _ = room_tx.close().await;
    let _ = client_tx.close().await;

    Ok(())
}
