use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock};

use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, EndpointId};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, OnceCell};

use crate::ALPN;

static ENDPOINT: OnceCell<Endpoint> = OnceCell::const_new();

const ONLINE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

static TUNNELS: LazyLock<Mutex<HashMap<EndpointId, SocketAddr>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub async fn open(id: EndpointId) -> anyhow::Result<SocketAddr> {
    let mut tunnels = TUNNELS.lock().await;
    if let Some(addr) = tunnels.get(&id) {
        return Ok(*addr);
    }

    let endpoint = ENDPOINT
        .get_or_try_init(|| Endpoint::bind(presets::N0))
        .await?
        .clone();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    tokio::spawn(forward(endpoint, id, listener));
    tunnels.insert(id, addr);

    Ok(addr)
}

async fn forward(endpoint: Endpoint, id: EndpointId, listener: TcpListener) {
    let link = Arc::new(Mutex::new(None));

    while let Ok((tcp, _)) = listener.accept().await {
        let endpoint = endpoint.clone();
        let link = link.clone();
        tokio::spawn(async move {
            if let Err(error) = pipe(&endpoint, id, &link, tcp).await {
                log::warn!("tunnel to {id} ended: {error:#}");
            }
        });
    }
}

async fn pipe(
    endpoint: &Endpoint,
    id: EndpointId,
    link: &Mutex<Option<Connection>>,
    mut tcp: TcpStream,
) -> anyhow::Result<()> {
    let connection = connect(endpoint, id, link).await?;
    let (send, recv) = connection.open_bi().await?;
    let mut stream = tokio::io::join(recv, send);

    tokio::io::copy_bidirectional(&mut tcp, &mut stream).await?;

    Ok(())
}

async fn connect(
    endpoint: &Endpoint,
    id: EndpointId,
    link: &Mutex<Option<Connection>>,
) -> anyhow::Result<Connection> {
    let mut link = link.lock().await;
    if let Some(connection) = link.as_ref()
        && connection.close_reason().is_none()
    {
        return Ok(connection.clone());
    }

    // dialing before the home relay is up fails at once and leaves the device offline until the next poll
    let _ = tokio::time::timeout(ONLINE_WAIT, endpoint.online()).await;
    let connection = endpoint.connect(id, ALPN).await?;
    *link = Some(connection.clone());

    Ok(connection)
}

pub fn use_endpoint(endpoint: Endpoint) {
    if ENDPOINT.set(endpoint).is_err() {
        log::warn!("the tunnel endpoint was already in use");
    }
}
