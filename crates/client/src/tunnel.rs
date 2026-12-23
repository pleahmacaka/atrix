use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Context;
use futures_util::FutureExt;
use iroh::endpoint::{
    ConnectOptions, Connection, ConnectionError, QuicTransportConfig, VarInt, presets,
};
use iroh::{Endpoint, EndpointId, SecretKey};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, OnceCell, broadcast};

use crate::wire;

static ENDPOINT: OnceCell<Endpoint> = OnceCell::const_new();

static IDENTITY: OnceLock<(SecretKey, String)> = OnceLock::new();

const ONLINE_WAIT: Duration = Duration::from_secs(10);

const DIAL_WAIT: Duration = Duration::from_secs(30);

const REACH_WAIT: Duration = Duration::from_secs(3);

const HEARTBEAT: Duration = Duration::from_secs(2);

const SILENCE_MS: u32 = 6_000;

const FAREWELL: Duration = Duration::from_millis(500);

const SETTLE: Duration = Duration::from_millis(100);

const RELEASE_REST: Duration = Duration::from_secs(60);

static STALE: LazyLock<broadcast::Sender<EndpointId>> = LazyLock::new(|| broadcast::channel(16).0);

const BUFFER: usize = 64 << 10;

type Tunnel = (SocketAddr, Arc<Mutex<Link>>);

static TUNNELS: LazyLock<Mutex<HashMap<EndpointId, Tunnel>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub async fn open(id: EndpointId) -> anyhow::Result<SocketAddr> {
    let mut tunnels = TUNNELS.lock().await;
    if let Some((addr, _)) = tunnels.get(&id) {
        return Ok(*addr);
    }

    let endpoint = ENDPOINT
        .get_or_try_init(|| {
            let builder = Endpoint::builder(presets::N0).transport_config(transport());
            match IDENTITY.get() {
                Some((key, _)) => builder.secret_key(key.clone()),
                None => builder,
            }
            .bind()
        })
        .await?
        .clone();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    let link = Arc::new(Mutex::new(Link::default()));
    tokio::spawn(forward(endpoint, id, link.clone(), listener));
    tunnels.insert(id, (addr, link));

    Ok(addr)
}

#[derive(Default)]
struct Link {
    connection: Option<Connection>,
    failed: Option<Instant>,
    released: Option<Instant>,
}

#[must_use]
pub fn transport() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .keep_alive_interval(HEARTBEAT)
        .max_idle_timeout(Some(VarInt::from_u32(SILENCE_MS).into()))
        .build()
}

pub async fn leave() {
    if let Some(endpoint) = ENDPOINT.get() {
        let _ = tokio::time::timeout(FAREWELL, endpoint.close()).await;
    }
}

// a connection that slept through a suspend looks alive until it times out
pub async fn redial() {
    let Some(endpoint) = ENDPOINT.get() else {
        return;
    };
    let links: Vec<_> = (TUNNELS.lock().await.values())
        .map(|(_, link)| link.clone())
        .collect();
    for link in links {
        if let Some(connection) = link.lock().await.connection.take() {
            connection.close(0_u32.into(), b"resumed");
        }
    }
    endpoint.network_change().await;
}

async fn forward(
    endpoint: Endpoint,
    id: EndpointId,
    link: Arc<Mutex<Link>>,
    listener: TcpListener,
) {
    while let Ok((tcp, _)) = listener.accept().await {
        let endpoint = endpoint.clone();
        let link = link.clone();
        tokio::spawn(async move {
            if let Err(error) = pipe(&endpoint, id, &link, tcp).await {
                log::debug!("tunnel to {id} ended: {error:#}");
            }
        });
    }
}

async fn pipe(
    endpoint: &Endpoint,
    id: EndpointId,
    link: &Mutex<Link>,
    mut tcp: TcpStream,
) -> anyhow::Result<()> {
    let connection = connect(endpoint, id, link).await?;
    let (send, recv) = connection.open_bi().await?;
    let mut stream = wire::asking(&connection, send, recv);

    tokio::io::copy_bidirectional_with_sizes(&mut tcp, &mut stream, BUFFER, BUFFER).await?;

    Ok(())
}

async fn connect(
    endpoint: &Endpoint,
    id: EndpointId,
    link: &Mutex<Link>,
) -> anyhow::Result<Connection> {
    let asked = Instant::now();
    let mut link = link.lock().await;
    if let Some(connection) = &link.connection
        && connection.close_reason().is_none()
    {
        return Ok(connection.clone());
    }
    // everyone who waited for the dial that just failed shares its result
    anyhow::ensure!(
        link.failed.is_none_or(|failed| failed < asked),
        "the device did not answer"
    );

    let lost = matches!(
        link.connection.as_ref().and_then(Connection::close_reason),
        Some(ConnectionError::TimedOut)
    );
    let dialed = dial(endpoint, id, lost, &mut link.released).await;
    link.failed = dialed.is_err().then(Instant::now);
    if dialed.is_ok() {
        link.released = None;
    }
    link.connection = dialed.as_ref().ok().cloned();

    dialed
}

#[must_use]
pub fn stale() -> broadcast::Receiver<EndpointId> {
    STALE.subscribe()
}

// iroh#4600: a dial only tries the path of the other open connection to that device, even a dead one
async fn release(id: EndpointId, released: &mut Option<Instant>) {
    if released.is_some_and(|at| at.elapsed() < RELEASE_REST) {
        return;
    }
    if STALE.send(id).is_ok() {
        *released = Some(Instant::now());
        tokio::time::sleep(SETTLE).await;
    }
}

async fn dial(
    endpoint: &Endpoint,
    id: EndpointId,
    mut lost: bool,
    released: &mut Option<Instant>,
) -> anyhow::Result<Connection> {
    let mut ready = endpoint.online().now_or_never().is_some();
    let dialed = async {
        let mut limit = REACH_WAIT;
        loop {
            if lost {
                release(id, released).await;
            }
            match tokio::time::timeout(limit, reach(endpoint, id)).await {
                Ok(Err(_)) if !ready => {
                    // the relay takes seconds to come up after a start, and only some networks need it for the first dial
                    let _ = tokio::time::timeout(ONLINE_WAIT, endpoint.online()).await;
                    ready = true;
                }
                Ok(dialed) => return dialed,
                // a handshake lost while the other side starts is repeated ever more slowly, a new one is faster
                Err(_) => {
                    limit *= 2;
                    lost = true;
                }
            }
        }
    };

    tokio::time::timeout(DIAL_WAIT, dialed)
        .await
        .context("the device did not answer in time")?
}

async fn reach(endpoint: &Endpoint, id: EndpointId) -> anyhow::Result<Connection> {
    let mut protocols = wire::protocols().into_iter();
    let first = protocols.next().unwrap_or_default();
    let options = ConnectOptions::new().with_additional_alpns(protocols.collect());
    let connecting = endpoint.connect_with_opts(id, &first, options).await?;

    Ok(connecting.await?)
}

pub fn use_endpoint(endpoint: Endpoint) {
    if ENDPOINT.set(endpoint).is_err() {
        log::warn!("the tunnel endpoint was already in use");
    }
}

pub fn identify(key: SecretKey, name: String) {
    if IDENTITY.set((key, name)).is_err() {
        log::warn!("this device already has an identity");
    }
}

pub fn identity() -> Option<(EndpointId, &'static str)> {
    IDENTITY
        .get()
        .map(|(key, name)| (key.public(), name.as_str()))
}
