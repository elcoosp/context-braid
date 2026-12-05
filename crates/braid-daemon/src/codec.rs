//! Bounded line-delimited JSON codec shared by both wire modes (M7 T1, ADR
//! 0003): newline-terminated UTF-8 JSON, one object per line, with the REQ-041
//! 1 MiB frame limit enforced without buffering the excess.

use braid_proto::IpcMessage;
use serde_json::Value;
use tokio::io::AsyncReadExt;

/// H-007: inbound JSON lines larger than 1 MiB are refused (the browser's
/// native-messaging ceiling), not buffered.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// H-007 error for lines beyond [`MAX_LINE_BYTES`].
#[derive(Debug)]
pub struct LineTooLong {
    pub discarded: usize,
}

/// Reads one newline-terminated JSON line, bounded by `max` bytes.
///
/// Returns `Ok(None)` on clean EOF and `Err(LineTooLong)` after draining an
/// over-long line, so the caller can answer with an error reply and keep the
/// connection usable (REQ-041: drained, connection usable).
///
/// Generic over any async reader (M25 `docs/milestones/M25.md`: the "JSON
/// line codec" fuzz target and property suite run against an in-memory
/// duplex, not just a socket half), with the production callers unchanged.
///
/// # Errors
///
/// Only the [`LineTooLong`] frame violation is reported; clean EOF and mid-line
/// read errors surface as `Ok(None)`.
pub async fn read_line_bounded<R>(
    reader: &mut tokio::io::BufReader<R>,
) -> Result<Option<String>, LineTooLong>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut buf = Vec::with_capacity(4096);
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte).await {
            Ok(0) => {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            Ok(_) => {
                if byte[0] == b'\n' {
                    break;
                }
                if buf.len() >= MAX_LINE_BYTES {
                    // Drain the rest of the oversized line before returning,
                    // so the next read starts at a message boundary. The
                    // triggering byte is the first discarded byte (M25: the
                    // drain count covers every over-cap byte, pinned by the
                    // codec property suite).
                    let mut discarded = 1usize;
                    loop {
                        match reader.read(&mut byte).await {
                            Ok(0) | Err(_) => return Err(LineTooLong { discarded }),
                            Ok(_) if byte[0] == b'\n' => return Err(LineTooLong { discarded }),
                            Ok(_) => discarded += 1,
                        }
                    }
                }
                buf.push(byte[0]);
            }
            Err(err) => {
                if buf.is_empty() {
                    return Ok(None);
                }
                tracing::debug!("socket read error mid-line: {err}");
                return Ok(None);
            }
        }
    }
    let trimmed = String::from_utf8_lossy(&buf).trim().to_string();
    if trimmed.is_empty() {
        // Treat blank lines as keep-alives: loop back for the next line.
        return Box::pin(read_line_bounded(reader)).await;
    }
    Ok(Some(trimmed))
}

/// Writes one legacy v1 error reply line (`{"type":"error",…}`, the M0 H-020
/// shape) and flushes.
pub async fn send_error_reply(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    code: u16,
    message: &str,
) {
    let reply = IpcMessage::Error {
        code,
        message: message.to_string(),
    };
    if let Ok(line) = serde_json::to_string(&reply) {
        write_line(writer, &line).await;
    }
}

/// Writes one JSON line (newline-terminated) and flushes; socket failures are
/// swallowed so callers keep their own error policy.
pub async fn write_line(writer: &mut tokio::net::unix::OwnedWriteHalf, line: &str) {
    use tokio::io::AsyncWriteExt;
    let _ = writer.write_all(line.as_bytes()).await; // best-effort write to a dying peer.
    let _ = writer.write_all(b"\n").await; // best-effort write to a dying peer.
    let _ = writer.flush().await; // best-effort write to a dying peer.
}

/// Whether a pushed payload should reach the subscriber that declared
/// `browser` (H-019): commands carry their target `browser`; payloads without
/// a `browser` field (config sync) go to everyone.
#[must_use]
pub fn payload_targets_browser(payload: &str, subscriber_browser: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return false;
    };
    match value.get("browser").and_then(|b| b.as_str()) {
        None => true,
        Some(target) => {
            subscriber_browser == "all" || target.eq_ignore_ascii_case(subscriber_browser)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::payload_targets_browser;

    /// H-019: commands carry their target browser; only matching subscribers
    /// receive them, while payloads without a browser field broadcast.
    #[test]
    fn pushed_payloads_route_by_declared_browser() {
        let cmd = serde_json::json!({
            "type": "browser_command",
            "browser": "brave",
            "commands": []
        })
        .to_string();
        assert!(payload_targets_browser(&cmd, "brave"));
        assert!(payload_targets_browser(&cmd, "BRAVE"), "case-insensitive");
        assert!(!payload_targets_browser(&cmd, "chrome"));
        let all = serde_json::json!({"type": "sync_config", "auto_download_zip": true}).to_string();
        assert!(
            payload_targets_browser(&all, "chrome"),
            "no browser field ⇒ broadcast"
        );
        assert!(
            payload_targets_browser(&cmd, "all"),
            "subscriber 'all' sees everything"
        );
        assert!(!payload_targets_browser("not json", "brave"));
    }
}
