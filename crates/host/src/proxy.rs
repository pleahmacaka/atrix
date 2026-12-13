use acp_room::link;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::Message;

pub async fn proxy<S: AsyncRead + AsyncWrite + Unpin>(
    client: tokio_tungstenite::WebSocketStream<S>,
    rooms: &str,
    room: &str,
    since: Option<u64>,
    observe: impl Fn(&str),
) -> anyhow::Result<()> {
    let mut url = link::room_url(rooms, room);
    if let Some(seq) = since {
        url.push_str(&format!("?since={seq}"));
    }

    let (upstream, _) = tokio_tungstenite::connect_async(url).await?;
    let (mut client_tx, mut client_rx) = client.split();
    let (mut room_tx, mut room_rx) = upstream.split();

    loop {
        tokio::select! {
            message = client_rx.next() => match message {
                Some(Ok(message @ Message::Text(_))) => room_tx.send(message).await?,
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            message = room_rx.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    observe(text.as_str());
                    client_tx.send(Message::Text(text)).await?;
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }

    let _ = room_tx.close().await;
    let _ = client_tx.close().await;

    Ok(())
}
