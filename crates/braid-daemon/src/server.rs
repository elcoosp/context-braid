//! Unix-socket server: bounded line-delimited JSON protocol, host push
//! subscriptions with browser-scoped routing and the singleton daemon lock.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-1/WP-2): everything lives in the
//! private 0700 run directory (H-003/H-005), lines are capped at 1 MiB
//! (H-007), malformed input gets a typed error reply and never closes the
//! connection (H-020), broadcast lag is recovered instead of terminating the
//! subscription (H-018), and pushed commands are routed only to the
//! subscriber that declared the matching browser (H-019).

use crate::dispatch::dispatch_ipc_message;
use crate::state::DaemonState;
use anyhow::Result;
use braid_model::BraidConfig;
use braid_proto::IpcMessage;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{RwLock, broadcast};
use tracing::{debug, error, info, warn};

/// H-007: inbound JSON lines larger than 1 MiB are refused (the browser's
/// native-messaging ceiling), not buffered.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Reads one newline-terminated JSON line, bounded by `max` bytes.
///
/// Returns `Ok(None)` on clean EOF and `Err(LineTooLong)` after draining an
/// over-long line, so the caller can answer with an error reply and keep the
/// connection usable.
async fn read_line_bounded(
    reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
) -> Result<Option<String>, LineTooLong> {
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
                    // so the next read starts at a message boundary.
                    let mut discarded = 0usize;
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
                debug!("socket read error mid-line: {err}");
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

/// H-007 error for lines beyond [`MAX_LINE_BYTES`].
#[derive(Debug)]
pub struct LineTooLong {
    pub discarded: usize,
}

/// Whether a pushed payload should reach the subscriber that declared
/// `browser` (H-019): commands carry their target `browser`; payloads without
/// a `browser` field (config sync) go to everyone.
#[must_use]
fn payload_targets_browser(payload: &str, subscriber_browser: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
        return false;
    };
    match value.get("browser").and_then(|b| b.as_str()) {
        None => true,
        Some(target) => {
            subscriber_browser == "all" || target.eq_ignore_ascii_case(subscriber_browser)
        }
    }
}

async fn send_error_reply(writer: &mut tokio::net::unix::OwnedWriteHalf, code: u16, message: &str) {
    let reply = IpcMessage::Error {
        code,
        message: message.to_string(),
    };
    if let Ok(line) = serde_json::to_string(&reply) {
        let _ = writer.write_all(line.as_bytes()).await;
        let _ = writer.write_all(b"\n").await;
        let _ = writer.flush().await;
    }
}

async fn handle_client(stream: UnixStream, state: Arc<RwLock<DaemonState>>) -> Result<()> {
    // H-003: refuse connections from other local users before reading.
    if let Ok(cred) = stream.peer_cred()
        && !braid_platform::unix::peer_uid_is_self(cred.uid())
    {
        warn!("refused IPC connection from foreign uid {}", cred.uid());
        return Ok(());
    }
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    loop {
        let line = match read_line_bounded(&mut lines).await {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(()),
            Err(LineTooLong { discarded }) => {
                warn!("dropped oversized IPC line ({discarded} bytes discarded)");
                send_error_reply(&mut writer, 1001, "line exceeds the 1 MiB limit").await;
                continue;
            }
        };
        let msg: IpcMessage = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                // H-020: answer malformed input, keep the connection open.
                warn!("malformed JSON IPC: {e}");
                send_error_reply(&mut writer, 1002, "malformed JSON request").await;
                continue;
            }
        };
        if let IpcMessage::SubscribeHost { browser } = msg {
            serve_subscription(&browser, &mut writer, &state).await;
            return Ok(());
        }
        match dispatch_ipc_message(msg, &state).await {
            Ok(response) => match serde_json::to_string(&response) {
                Ok(out) => {
                    writer.write_all(out.as_bytes()).await?;
                    writer.write_all(b"\n").await?;
                    writer.flush().await?;
                }
                Err(err) => {
                    error!("response serialization failed: {err}");
                    send_error_reply(&mut writer, 1003, "response serialization failed").await;
                }
            },
            Err(e) => {
                // H-020: a handler error must not close the client connection.
                error!("IPC handler failed: {e:#}");
                send_error_reply(&mut writer, 4000, &format!("{e:#}")).await;
            }
        }
    }
}

/// Push-subscription loop for one host connection (H-018/H-019).
async fn serve_subscription(
    browser: &str,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    state: &Arc<RwLock<DaemonState>>,
) {
    let (mut rx, auto_dl) = {
        let st = state.read().await;
        (st.push_tx.subscribe(), st.config.auto_download_zip)
    };
    let cfg_msg = serde_json::json!({ "type": "sync_config", "auto_download_zip": auto_dl });
    if let Ok(cfg_line) = serde_json::to_string(&cfg_msg) {
        let _ = writer.write_all(cfg_line.as_bytes()).await;
        let _ = writer.write_all(b"\n").await;
        let _ = writer.flush().await;
    }
    loop {
        match rx.recv().await {
            Ok(payload) => {
                // H-019: a payload for another browser is skipped, never
                // fatal for the subscription.
                if !payload_targets_browser(&payload, browser) {
                    continue;
                }
                if writer.write_all(payload.as_bytes()).await.is_err()
                    || writer.write_all(b"\n").await.is_err()
                    || writer.flush().await.is_err()
                {
                    return;
                }
            }
            Err(broadcast::error::RecvError::Lagged(n)) => {
                // H-018: a slow subscriber must not terminate its own
                // subscription; log and continue with the next snapshot.
                warn!("push subscriber lagged, {n} messages skipped; continuing");
            }
            Err(broadcast::error::RecvError::Closed) => {
                return;
            }
        }
    }
}

fn prepare_socket_path(sock_path: &Path) -> Result<()> {
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            // H-003: the run directory is private to the user (0700).
            let _ = fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn leave_migration_symlink(sock_path: &Path) {
    // H-003: old clients connect to `/tmp/braid.sock`; leave a best-effort
    // symlink there for one release. Never overwrite an existing file.
    let legacy = Path::new("/tmp/braid.sock");
    if !legacy.exists()
        && let Err(err) = std::os::unix::fs::symlink(sock_path, legacy)
    {
        debug!("could not leave /tmp/braid.sock migration symlink: {err}");
    }
}

/// Serves IPC clients on an already-bound listener (test seam for
/// `run_daemon`; the H-020 accept resilience lives here).
///
/// # Errors
///
/// Returns an error when the listener itself fails permanently.
pub async fn serve(listener: UnixListener, state: Arc<RwLock<DaemonState>>) -> Result<()> {
    // H-020: accept errors (EMFILE, ECONNABORTED, …) log and back off instead
    // of terminating the daemon.
    let mut backoff_ms: u64 = 50;
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                backoff_ms = 50;
                let st = Arc::clone(&state);
                tokio::spawn(async move {
                    if let Err(e) = handle_client(stream, st).await {
                        error!("client loop failed: {e:#}");
                    }
                });
            }
            Err(err) => {
                error!("accept failed: {err}; retrying in {backoff_ms}ms");
                tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                backoff_ms = (backoff_ms * 2).min(2_000);
            }
        }
    }
}

/// Runs the daemon accept loop until the process is killed.
///
/// # Errors
///
/// Returns an error when the singleton lock, config load, socket bind or
/// accept loop fails.
pub async fn run_daemon() -> Result<()> {
    // H-005: the singleton lock moves out of world-readable /tmp.
    let lock_path: PathBuf = std::env::var("CONTEXT_BRAID_LOCK_FILE").map_or_else(
        |_| braid_model::default_run_dir().join("braid.daemon.lock"),
        PathBuf::from,
    );
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let Some(_daemon_lock) = braid_platform::try_singleton_lock(Path::new(&lock_path))? else {
        info!("another braid daemon is already active — stopping this duplicate");
        return Ok(());
    };

    tracing_subscriber::fmt::init();
    let config = BraidConfig::load_or_default()?;
    let sock_path = PathBuf::from(&config.daemon.socket_path);
    prepare_socket_path(&sock_path)?;
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)?;
    #[cfg(unix)]
    {
        // H-003: the socket itself is 0600 — owner read/write only.
        let _ = fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        leave_migration_symlink(&sock_path);
    }
    let (push_tx, _) = broadcast::channel(64);
    info!("braid daemon ready on {}", sock_path.display());
    let state = Arc::new(RwLock::new(DaemonState::new(
        config,
        push_tx,
        braid_platform::default_handles(),
    )));
    serve(listener, state).await
}

#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;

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
