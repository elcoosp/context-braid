//! The relay's TCP layer (M138 T1): strict minimal HTTP/1.1 over a Tokio
//! listener. Deliberately narrow — one request per connection
//! (`Connection: close`), no chunked transfer encoding, caps on every
//! dimension (request line, header block, body) — so the audit surface
//! stays small (INV-10: every input is size-bounded). All relay logic
//! lives in [`crate::RelayState::handle`]; this module only parses and
//! forwards.

use crate::{RelayConfig, RelayReply, RelayRequest, RelayState};
use anyhow::{Context, Result};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The request-line cap (2 KiB — paths carry tokens, not documents).
const REQUEST_LINE_CAP: usize = 2 * 1024;
/// The header-block cap (8 KiB).
const HEADER_BLOCK_CAP: usize = 8 * 1024;
/// The maximum header count.
const MAX_HEADERS: usize = 64;
/// The server-side drain cap for an oversized upload (the connection is
/// closed after at most this much extra bytes are read).
const DRAIN_CAP: usize = 4 * 1024;

/// A running relay: the bound address (tests bind port 0) and a handle
/// that stops the accept loop.
pub struct RelayServer {
    /// The address the relay listens on.
    pub addr: std::net::SocketAddr,
    shutdown: tokio::sync::watch::Sender<bool>,
    join: tokio::task::JoinHandle<()>,
}

impl RelayServer {
    /// Stops the accept loop (in-flight requests are answered first).
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(true);
        let _ = self.join.await;
    }
}

/// Binds and serves the relay until [`RelayServer::shutdown`]. The TTL
/// sweep runs on a background interval (production belt-and-braces; the
/// tests drive [`RelayState::sweep_expired`] directly with the injected
/// clock).
///
/// # Errors
///
/// Fails when the listener cannot bind or the storage root cannot be
/// created.
pub async fn serve(config: RelayConfig) -> Result<RelayServer> {
    std::fs::create_dir_all(config.data_dir.join("payloads"))
        .with_context(|| format!("creating {}", config.data_dir.display()))?;
    std::fs::create_dir_all(config.data_dir.join("meta"))
        .with_context(|| format!("creating {}", config.data_dir.display()))?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("binding the relay listener")?;
    let addr = listener.local_addr().context("reading the relay address")?;
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = RelayState::new(config, None);
    let sweep_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;
            sweep_state.sweep_expired();
        }
    });
    let join = tokio::spawn(async move {
        let mut shutdown = shutdown_rx;
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                accepted = listener.accept() => {
                    let Ok((stream, peer)) = accepted else { break };
                    let state = Arc::clone(&state);
                    tokio::spawn(async move {
                        answer_connection(stream, peer, state).await;
                    });
                }
            }
        }
    });
    Ok(RelayServer {
        addr,
        shutdown: shutdown_tx,
        join,
    })
}

/// Parses one connection and answers one request (the relay serves one
/// request per connection — the audit surface stays one-shot).
async fn answer_connection(
    mut stream: TcpStream,
    peer: std::net::SocketAddr,
    state: Arc<RelayState>,
) {
    let reply = match read_request(&mut stream, state.as_ref(), &peer.ip().to_string()).await {
        Ok(reply) => reply,
        Err(error) => RelayReply {
            status: 400,
            headers: Vec::new(),
            body: error.to_string().into_bytes(),
        },
    };
    write_reply(&mut stream, &reply).await;
}

/// The head fields the relay routes on (a named struct keeps the parse
/// signature readable).
struct ParsedHead {
    method: String,
    path: String,
    content_length: Option<usize>,
    authorization: Option<String>,
    if_none_match: Option<String>,
}

/// Reads and caps one HTTP/1.1 request, then routes it through
/// [`RelayState::handle`].
async fn read_request(
    stream: &mut TcpStream,
    state: &RelayState,
    client: &str,
) -> Result<RelayReply> {
    let head = read_head(stream).await?;
    let parsed = parse_head(&head)?;
    if parsed.path.len() > REQUEST_LINE_CAP {
        anyhow::bail!("the request path exceeds the cap (414)");
    }
    let body_limit = usize::try_from(state_limit(state)).unwrap_or(usize::MAX);
    let body = if parsed.method == "POST" {
        let Some(length) = parsed.content_length else {
            anyhow::bail!("POST requires Content-Length (411)");
        };
        if length > body_limit {
            // Drain a bounded window so the client can finish writing,
            // then refuse.
            let _ = read_exact_capped(stream, DRAIN_CAP.min(length)).await;
            anyhow::bail!("the payload exceeds the relay cap (413)");
        }
        read_exact_capped(stream, length).await?
    } else {
        Vec::new()
    };
    Ok(state.handle(&RelayRequest {
        method: parsed.method,
        path: parsed.path,
        authorization: parsed.authorization,
        if_none_match: parsed.if_none_match,
        body,
        client: client.to_owned(),
    }))
}

/// The server-wide body cap (the router re-checks the grant cap).
fn state_limit(state: &RelayState) -> u64 {
    state.max_bytes()
}

/// Reads until the blank line, capped (INV-10).
async fn read_head(stream: &mut TcpStream) -> Result<String> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if buffer.len() > HEADER_BLOCK_CAP {
            anyhow::bail!("the header block exceeds the cap (431)");
        }
        let read = stream
            .read(&mut byte)
            .await
            .context("reading the request")?;
        if read == 0 {
            anyhow::bail!("the client closed before the head completed");
        }
        buffer.push(byte[0]);
        if buffer.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8(buffer).context("the request head is not UTF-8")
}

/// Reads exactly `length` bytes (capped; short reads are errors).
async fn read_exact_capped(stream: &mut TcpStream, length: usize) -> Result<Vec<u8>> {
    let mut buffer = vec![0u8; length];
    stream
        .read_exact(&mut buffer)
        .await
        .context("reading the request body")?;
    Ok(buffer)
}

/// Parses the head into the fields the relay routes on.
fn parse_head(head: &str) -> Result<ParsedHead> {
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split(' ');
    let method = parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| anyhow::anyhow!("the request line carries no method"))?
        .to_owned();
    let path = parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| anyhow::anyhow!("the request line carries no path"))?
        .to_owned();
    let mut content_length = None;
    let mut authorization = None;
    let mut if_none_match = None;
    let mut headers = 0usize;
    for line in lines {
        if line.is_empty() {
            break;
        }
        headers += 1;
        if headers > MAX_HEADERS {
            anyhow::bail!("too many headers (431)");
        }
        let Some((name, value)) = line.split_once(':') else {
            anyhow::bail!("malformed header line");
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_owned();
        match name.as_str() {
            "content-length" => {
                let length: usize = value
                    .parse()
                    .map_err(|_| anyhow::anyhow!("malformed Content-Length"))?;
                content_length = Some(length);
            }
            "authorization" => authorization = Some(value),
            "if-none-match" => if_none_match = Some(value),
            "transfer-encoding" => anyhow::bail!("chunked transfer encoding is not supported"),
            _ => {}
        }
    }
    Ok(ParsedHead {
        method,
        path,
        content_length,
        authorization,
        if_none_match,
    })
}

/// Writes one reply and closes the connection.
async fn write_reply(stream: &mut TcpStream, reply: &RelayReply) {
    use std::fmt::Write as _;
    let reason = reason_phrase(reply.status);
    let mut head = format!("HTTP/1.1 {} {}\r\n", reply.status, reason);
    head.push_str("Connection: close\r\n");
    for (name, value) in &reply.headers {
        let _ = write!(head, "{name}: {value}\r\n");
    }
    let _ = write!(head, "Content-Length: {}\r\n\r\n", reply.body.len());
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(&reply.body);
    let _ = stream.write_all(&bytes).await;
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

/// The status text subset the relay answers with.
fn reason_phrase(status: u16) -> &'static str {
    match status {
        201 => "Created",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        _ => "Unknown",
    }
}
