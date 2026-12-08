//! Shared test harness for the forge provider test-suites (M78): the same
//! deterministic HTTP/1.1 mock the M73 suite hand-rolls, extracted once so
//! the GitHub and GitLab fixtures and the shared conformance battery
//! (`tests/forge_conformance.rs`) speak one transport vocabulary.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The responder signature: `(request path, raw headers) -> full response
/// bytes`.
pub type Responder = Arc<dyn Fn(&str, &str) -> Vec<u8> + Send + Sync>;

/// A tiny deterministic HTTP/1.1 mock: routes are matched by path prefix
/// and answered with the pre-built response bytes (M73 harness
/// conventions, shared).
pub struct MockForge {
    addr: String,
    hits: Arc<AtomicUsize>,
    handle: tokio::task::JoinHandle<()>,
}

impl MockForge {
    /// Spawns the mock; `answer` receives the request path (and the raw
    /// headers block) and returns the full HTTP response bytes.
    pub async fn spawn(answer: Responder) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hit_counter = Arc::clone(&hits);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                let hits = Arc::clone(&hit_counter);
                tokio::spawn(async move {
                    let _ = serve_one(stream, answer, hits).await;
                });
            }
        });
        Ok(Self { addr, hits, handle })
    }

    /// The API root the provider is pointed at.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// How many requests the mock answered (budget/304 evidence).
    pub fn hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }

    pub fn shutdown(self) {
        self.handle.abort();
    }
}

async fn serve_one(
    stream: TcpStream,
    answer: Responder,
    hits: Arc<AtomicUsize>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
        headers.push_str(&line);
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    hits.fetch_add(1, Ordering::Relaxed);
    // The request line rides the header block so verb-level assertions can
    // read the method (M79 action-verb tests); the recorded fixtures
    // ignore it.
    let mut with_request_line = request_line;
    with_request_line.push_str("\r\n");
    with_request_line.push_str(&headers);
    let body = answer(&path, &with_request_line);
    reader.get_mut().write_all(&body).await?;
    reader.get_mut().flush().await?;
    Ok(())
}

/// A 200 JSON response with optional extra headers.
pub fn ok_response(body: &str, extra_headers: &[&str]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for header in extra_headers {
        response.push_str(header);
        response.push_str("\r\n");
    }
    response.push_str("\r\n");
    response.push_str(body);
    response.into_bytes()
}

/// A non-2xx JSON response with optional extra headers.
pub fn error_response(status: &str, extra_headers: &[&str]) -> Vec<u8> {
    let body = "{\"message\":\"nope\"}";
    let mut response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for header in extra_headers {
        response.push_str(header);
        response.push_str("\r\n");
    }
    response.push_str("\r\n");
    response.push_str(body);
    response.into_bytes()
}

/// Every test binary embeds this module as its own target, and the
/// per-target dead-code pass flags helpers some binaries do not touch. A
/// smoke check keeps the shared harness honestly wired in all of them —
/// no lint suppression needed.
#[cfg(test)]
mod shared_harness_self_check {
    use super::*;

    /// `error_response` renders a non-2xx HTTP frame with the extra
    /// headers verbatim.
    #[test]
    fn error_response_renders_status_and_headers() {
        let bytes = error_response("404 Not Found", &["ETag: \"x\""]);
        let text = String::from_utf8(bytes).unwrap_or_default();
        assert!(
            text.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "got: {text}"
        );
        assert!(text.contains("ETag: \"x\""), "got: {text}");
    }

    /// The hit counter is wired into the mock plumbing (fresh mock: zero
    /// hits, and the accessor reads it back).
    #[tokio::test]
    async fn fresh_mock_reports_zero_hits() -> anyhow::Result<()> {
        let forge = MockForge::spawn(Arc::new(|_path, _headers| ok_response("{}", &[]))).await?;
        assert_eq!(forge.hits(), 0);
        forge.shutdown();
        Ok(())
    }
}
