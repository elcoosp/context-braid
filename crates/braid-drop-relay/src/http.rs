//! Minimal HTTP/1.1 framing for the relay (M138 T1,
//! `docs/milestones/M138.md`): a total, bounded request reader and a
//! response writer over a tokio `TcpListener`. The relay speaks only the
//! four verbs [`DropRelay::handle_request`](crate::DropRelay::handle_request)
//! dispatches; malformed requests fail `400` (INV-11: untrusted input is
//! data, never panics).
//!
//! The framing is intentionally small and dependency-free: no `hyper`/`axum`
//! enters the graph (the M4 license allow-list stays untouched), and the
//! request reader is bounded (`MAX_HEADER_BYTES`) so a malicious or buggy
//! client cannot exhaust the relay's memory before the size cap applies.

use crate::relay::{DropRelay, RelayResponse};
use anyhow::{Context, Result};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The maximum bytes of request headers the relay reads before answering
/// `431` (a single upload needs one path line, a `Content-Length`, an
/// optional `X-Drop-Name` and an optional `If-None-Match` — well under 1
/// KiB; 16 KiB is a generous bound for a reference relay).
const MAX_HEADER_BYTES: usize = 16 * 1024;

/// The read chunk size for the streaming header/body reader.
const READ_CHUNK: usize = 4 * 1024;

/// Serves the relay on `listener` (M138 T1). Each connection is handled on
/// its own task; the loop runs until the listener errors. Each connection
/// answers one request and closes (`Connection: close`) — the relay's
/// workload is one upload per agent turn, so HTTP keep-alive buys nothing.
///
/// # Errors
///
/// Bubbles an accept error (a closed listener stops the relay cleanly).
pub async fn serve(relay: Arc<DropRelay>, listener: TcpListener) -> Result<()> {
    loop {
        let (mut stream, _peer) = listener
            .accept()
            .await
            .context("the relay listener accept failed")?;
        let relay = Arc::clone(&relay);
        tokio::spawn(async move {
            if let Err(error) = handle_connection(&relay, &mut stream).await {
                tracing_like_log(&error);
            }
        });
    }
}

async fn handle_connection(relay: &DropRelay, stream: &mut TcpStream) -> Result<()> {
    // `None` means the peer closed the connection before sending a complete
    // request — answer nothing and let the connection drop.
    let Some(request) = read_request(stream).await? else {
        return Ok(());
    };
    let response = relay.handle_request(
        &request.method,
        &request.path,
        &request.headers,
        &request.body,
    );
    write_response(stream, &response).await
}

/// One parsed HTTP/1.1 request.
struct ParsedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// Reads and parses one HTTP/1.1 request (bounded; total on malformed input).
/// Returns `Ok(None)` when the peer closed the connection before a complete
/// request was received.
async fn read_request(stream: &mut TcpStream) -> Result<Option<ParsedRequest>> {
    let mut buffer = Vec::with_capacity(READ_CHUNK);
    let header_end = loop {
        if buffer.len() >= MAX_HEADER_BYTES {
            return Ok(Some(ParsedRequest {
                method: "BAD".into(),
                path: "/".into(),
                headers: Vec::new(),
                body: Vec::new(),
            }));
        }
        let mut chunk = [0u8; READ_CHUNK];
        let read = stream.read(&mut chunk).await.context("relay read failed")?;
        if read == 0 && buffer.is_empty() {
            return Ok(None);
        }
        if read == 0 {
            // Closed mid-header: answer `BAD` so the dispatcher fails closed.
            return Ok(Some(ParsedRequest {
                method: "BAD".into(),
                path: "/".into(),
                headers: Vec::new(),
                body: Vec::new(),
            }));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(index) = find_subsequence(&buffer, b"\r\n\r\n") {
            break index;
        }
    };

    let header_block = &buffer[..header_end];
    let (method, path) = parse_request_line(header_block);
    let headers = parse_headers(header_block);
    let content_length = header_value(&headers, "Content-Length")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buffer[(header_end + 4)..].to_vec();
    if body.len() < content_length {
        let mut remaining = content_length - body.len();
        while remaining > 0 {
            let mut chunk = [0u8; READ_CHUNK];
            let want = remaining.min(READ_CHUNK);
            let read = stream
                .read(&mut chunk[..want])
                .await
                .context("relay body read failed")?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read]);
            remaining -= read;
        }
    } else if body.len() > content_length {
        body.truncate(content_length);
    }
    Ok(Some(ParsedRequest {
        method,
        path,
        headers,
        body,
    }))
}

/// Writes one HTTP/1.1 response and closes the connection.
async fn write_response(stream: &mut TcpStream, response: &RelayResponse) -> Result<()> {
    let mut out = Vec::with_capacity(256 + response.body.len());
    out.extend_from_slice(
        format!(
            "HTTP/1.1 {} {}\r\n",
            response.status,
            reason_phrase(response.status)
        )
        .as_bytes(),
    );
    out.extend_from_slice(b"Connection: close\r\n");
    out.extend_from_slice(format!("Content-Length: {}\r\n", response.body.len()).as_bytes());
    for (name, value) in &response.headers {
        out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&response.body);
    stream.write_all(&out).await.context("relay write failed")?;
    stream.flush().await.context("relay flush failed")?;
    Ok(())
}

/// Parses the request line `METHOD SP TARGET SP HTTP/1.1` (total: a
/// malformed line yields a `BAD` method so `handle_request` answers `405`).
fn parse_request_line(header_block: &[u8]) -> (String, String) {
    let text = std::str::from_utf8(header_block).unwrap_or("");
    let first_line = text.split('\n').next().unwrap_or("");
    let trimmed = first_line.trim_end_matches('\r');
    let mut parts = trimmed.split_whitespace();
    let method = parts.next().unwrap_or("BAD").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    (method, path)
}

/// Parses `Name: Value` header lines (case-insensitive names, trimmed
/// values; the body separator line is skipped).
fn parse_headers(header_block: &[u8]) -> Vec<(String, String)> {
    let text = std::str::from_utf8(header_block).unwrap_or("");
    let mut headers = Vec::new();
    for line in text.split("\r\n").skip(1) {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    headers
}

fn header_value(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

/// The first index of `needle` in `haystack`, if present.
fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The reason phrase for the few status codes the relay emits (unknown codes
/// get an empty phrase — HTTP permits it).
fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    }
}

/// A best-effort, panic-free log stand-in (the relay binary has no tracing
/// subscriber; a failed connection is reported to stderr and dropped).
fn tracing_like_log(error: &anyhow::Error) {
    eprintln!("braid-drop-relay: connection dropped: {error}");
}
