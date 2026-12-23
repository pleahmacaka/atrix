use async_compression::Level;
use async_compression::tokio::bufread::DeflateDecoder;
use async_compression::tokio::write::DeflateEncoder;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use tokio::io::{AsyncRead, AsyncWrite, BufReader, Join, join};

use crate::ALPN;

const PACKED: &[u8] = b"atrix/1";

const BUFFER: usize = 64 << 10;

pub type Reader = Box<dyn AsyncRead + Send + Unpin>;

pub type Writer = Box<dyn AsyncWrite + Send + Unpin>;

// WebSocket clients mask what they send, so only the answers can shrink
#[must_use]
pub fn protocols() -> Vec<Vec<u8>> {
    vec![PACKED.to_vec(), ALPN.to_vec()]
}

fn packed(connection: &Connection) -> bool {
    connection.alpn() == PACKED
}

#[must_use]
pub fn answering(
    connection: &Connection,
    send: SendStream,
    recv: RecvStream,
) -> Join<RecvStream, Writer> {
    let send: Writer = if packed(connection) {
        Box::new(DeflateEncoder::with_quality(send, Level::Fastest))
    } else {
        Box::new(send)
    };

    join(recv, send)
}

#[must_use]
pub fn asking(
    connection: &Connection,
    send: SendStream,
    recv: RecvStream,
) -> Join<Reader, SendStream> {
    let recv: Reader = if packed(connection) {
        let recv = BufReader::with_capacity(BUFFER, recv);
        Box::new(DeflateDecoder::new(recv))
    } else {
        Box::new(recv)
    };

    join(recv, send)
}
