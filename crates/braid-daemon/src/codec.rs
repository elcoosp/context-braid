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
pub fn payload_targets_profile(
    payload: &str,
    subscriber_browser: &str,
    subscriber_profile: &str,
) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return false;
    };
    match value.get("browser").and_then(|b| b.as_str()) {
        None => true,
        Some(target) => {
            if subscriber_browser == "all" {
                return true;
            }
            // M46 T2 (`docs/milestones/M46.md`): the profile dimension — a
            // command for browser A/profile 1 never reaches profile 2. The
            // payload profile defaults to the shared legacy profile, so
            // pre-M46 payloads keep reaching pre-M46 subscribers.
            let payload_profile = value
                .get("profile_id")
                .and_then(|p| p.as_str())
                .unwrap_or(braid_proto::DEFAULT_PROFILE_ID);
            subscriber_profile == payload_profile && target.eq_ignore_ascii_case(subscriber_browser)
        }
    }
}

/// Whether a pushed payload is an M111 notification delivery — the app
/// channel's push never rides the v1 host subscription (the helper-era
/// transport never delivered alerts to browser hosts, and the delivery
/// targets the subscribed v2 connection, REQ-036). M115 T1: the lifecycle
/// withdrawal push (`notify_withdraw`) is excluded the same way — same
/// channel, same gate. M116 T1: the attention inbox's badge-count push
/// (`inbox_changed`) rides the same authenticated channel too — its
/// absence here leaked the raw push onto the v1 host wire (the M111
/// acceptance regression the repair pins).
#[must_use]
pub fn payload_is_notify_delivery(payload: &str) -> bool {
    serde_json::from_str::<Value>(payload).is_ok_and(|v| {
        let kind = v.get("type").and_then(Value::as_str);
        kind == Some("notify_deliver")
            || kind == Some("notify_withdraw")
            || kind == Some("inbox_changed")
    })
}

#[cfg(test)]
mod tests {
    use super::payload_targets_profile;

    /// M111 T1: the app channel's delivery push is recognized so the v1
    /// host loop can exclude it (browser hosts never see notifications).
    #[test]
    fn notify_delivery_payloads_are_recognized() {
        let push = serde_json::json!({
            "type": "notify_deliver",
            "payload": {"repo_name": "Workspace", "kind": "needs_attention"}
        })
        .to_string();
        assert!(super::payload_is_notify_delivery(&push));
        let config =
            serde_json::json!({"type": "sync_config", "auto_download_zip": true}).to_string();
        assert!(!super::payload_is_notify_delivery(&config));
        assert!(!super::payload_is_notify_delivery("not json"));
    }

    /// M115 T1: the withdrawal push is excluded from the v1 host
    /// subscription exactly like the delivery push (same channel).
    #[test]
    fn notify_withdrawal_payloads_are_recognized() {
        let push = serde_json::json!({
            "type": "notify_withdraw",
            "identifiers": ["session|s|1|needs_attention"],
            "reason": "focus",
        })
        .to_string();
        assert!(super::payload_is_notify_delivery(&push));
    }

    /// M116 T1 + the M111 acceptance repair: the attention inbox's
    /// badge-count push rides the same authenticated channel — a v1 host
    /// subscription never sees the raw push (the regression leaked it
    /// onto the host wire; pinned here and by
    /// `notify_delivery::m111_t1_v1_host_subscriptions_never_receive_notify_deliver`).
    #[test]
    fn inbox_changed_payloads_are_recognized() {
        let push = serde_json::json!({
            "type": "inbox_changed",
            "counts": {"needs_attention": 1},
        })
        .to_string();
        assert!(super::payload_is_notify_delivery(&push));
    }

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
        assert!(payload_targets_profile(&cmd, "brave", "default"));
        assert!(
            payload_targets_profile(&cmd, "BRAVE", "default"),
            "case-insensitive"
        );
        assert!(!payload_targets_profile(&cmd, "chrome", "default"));
        let all = serde_json::json!({"type": "sync_config", "auto_download_zip": true}).to_string();
        assert!(
            payload_targets_profile(&all, "chrome", "default"),
            "no browser field ⇒ broadcast"
        );
        assert!(
            payload_targets_profile(&cmd, "all", "whatever"),
            "subscriber 'all' sees everything"
        );
        assert!(!payload_targets_profile("not json", "brave", "default"));
    }

    /// M46 A1 (`docs/milestones/M46.md`): "A command for browser A/profile 1
    /// never reaches browser B or profile 2." Legacy payloads without a
    /// profile keep reaching the shared default profile.
    #[test]
    fn commands_route_by_browser_and_profile() {
        let scoped = serde_json::json!({
            "type": "browser_command",
            "browser": "arc",
            "profile_id": "work",
            "commands": []
        })
        .to_string();
        assert!(payload_targets_profile(&scoped, "arc", "work"));
        assert!(
            !payload_targets_profile(&scoped, "arc", "personal"),
            "profile 2 must not receive profile 1's command"
        );
        assert!(
            !payload_targets_profile(&scoped, "firefox", "work"),
            "browser B must not receive browser A's command"
        );
        let legacy = serde_json::json!({
            "type": "browser_command",
            "browser": "brave",
            "commands": []
        })
        .to_string();
        assert!(payload_targets_profile(&legacy, "brave", "default"));
        assert!(!payload_targets_profile(&legacy, "brave", "work"));
    }
}
