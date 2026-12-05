//! M24 T1 — the in-process fake native-messaging host and fake extension
//! client (`docs/milestones/M24.md`): the shipped forwarding semantics
//! (H-011 allow-list, H-062 real replies, H-007 frame ceilings) exercised
//! over an injected transport, so e2e pipeline tests need no spawned
//! process, browser or macOS.

use crate::{forward_allowed, read_frame, refusal_frame, request_reply, write_frame};
use anyhow::{Context, Result};
use std::io::Cursor;
use std::os::unix::net::UnixStream;
use std::path::Path;

/// The browser side of the pipeline: queues native-messaging payloads the
/// way the extension writes them to stdin, then exposes them as a framed
/// stream for the host to consume.
#[derive(Debug, Default)]
pub struct FakeExtensionClient {
    frames: Vec<String>,
}

impl FakeExtensionClient {
    /// A client with no queued frames.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues one payload (validated against the browser-side outbound
    /// ceiling, H-007) exactly as the extension would frame it.
    ///
    /// # Errors
    ///
    /// Returns an error when the payload exceeds the browser ceiling or is
    /// not valid JSON.
    pub fn queue(&mut self, payload: &str) -> Result<()> {
        serde_json::from_str::<serde_json::Value>(payload)
            .with_context(|| format!("payload is not JSON: {payload}"))?;
        let mut sink = Vec::new();
        write_frame(&mut sink, payload)?;
        self.frames.push(payload.to_string());
        Ok(())
    }

    /// Consumes the queued payloads into the framed input stream the fake
    /// host reads.
    ///
    /// # Errors
    ///
    /// Returns an error when framing fails (the ceiling checks already ran
    /// in [`Self::queue`]).
    pub fn into_input(self) -> Result<Cursor<Vec<u8>>> {
        let mut bytes = Vec::new();
        for frame in &self.frames {
            write_frame(&mut bytes, frame)?;
        }
        Ok(Cursor::new(bytes))
    }

    /// Parses the host's framed output into the reply payloads the fake
    /// extension would read (one JSON value per frame).
    ///
    /// # Errors
    ///
    /// Returns an error when a frame is malformed JSON.
    pub fn parse_output(bytes: &[u8]) -> Result<Vec<serde_json::Value>> {
        let mut cursor = Cursor::new(bytes.to_vec());
        let mut replies = Vec::new();
        while let Some(frame) = read_frame(&mut cursor)? {
            replies.push(serde_json::from_str(&frame).context("reply frame is not JSON")?);
        }
        Ok(replies)
    }
}

/// Runs the fake native-messaging host over the injected transport: the
/// same forwarding semantics as [`crate::run_host_with_args`] (allow-list,
/// identity stamping seam, one reply per frame) without spawning a process
/// or touching real stdio.
///
/// # Errors
///
/// Returns an error when the daemon socket is unreachable or a reply frame
/// cannot be written.
pub fn run_fake_host(
    sock_path: &Path,
    input: impl std::io::BufRead,
    output: &mut Vec<u8>,
) -> Result<()> {
    let mut sock = UnixStream::connect(sock_path)
        .with_context(|| format!("connecting to the daemon socket {}", sock_path.display()))?;
    sock.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    sock.set_write_timeout(Some(std::time::Duration::from_secs(5)))?;
    let mut reader = input;
    while let Some(payload) = read_frame(&mut reader)? {
        let trimmed = payload.trim().to_string();
        // H-011: only the allow-listed types cross the shim; refusals are
        // real typed error frames.
        if !forward_allowed(&trimmed) {
            write_frame(output, &refusal_frame())?;
            continue;
        }
        let reply = request_reply(&mut sock, &trimmed).unwrap_or_else(|| {
            serde_json::json!({
                "type": "error",
                "code": 1000,
                "message": "daemon did not answer the request"
            })
            .to_string()
        });
        write_frame(output, &reply)?;
    }
    Ok(())
}
