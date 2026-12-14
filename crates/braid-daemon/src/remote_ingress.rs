//! Remote-reporter ingress (M209 T1/T3, `docs/milestones/M209.md`): the
//! forwarded Unix-socket transport that receives `asp.report` frames from
//! SSH-forwarded remote agents and hands them to the registry actor.
//!
//! The daemon binds a second socket (sibling to `braid.sock`, named
//! `braid-remote.sock`) when `[remote].enabled` is set. A remote reporter
//! reached over `ssh -R` writes one JSON line per report:
//!
//! ```jsonc
//! {"host":"buildbot.lab","token":"tok-buildbot","report":{ /* AspReportParams */ }}
//! ```
//!
//! The ingress only parses and forwards — it holds no trust state. The
//! registry actor admits via [`braid_model::remote_host::RemoteHostPolicy`]
//! (so a config reload swaps trust without restarting the listener),
//! rate-limits per host through [`RemoteReporterRates`], resolves the repo
//! alias and feeds the report through the same ASP pipeline a local report
//! uses. A refusal carries the coded `E2001`/`E4005` wire string the reporter
//! client surfaces.
//!
//! Public seams:
//! - [`spawn_remote_ingress`] — the supervised listener task.
//! - [`RemoteReporterRates`] — the per-host token bucket (state on
//!   [`crate::state::DaemonState`]).
//! - [`RemoteReportFrame`] — the wire frame the reporter client writes.

use crate::actors::registry_msg::RegistryMsg;
use braid_model::remote_host::RemoteHostId;
use braid_proto::v2::AspReportParams;
use serde::Deserialize;
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio::time::{Duration, sleep};

/// Token-bucket burst budget per remote host (M209 T3, mirrors the ASP
/// per-uid budget so one runaway host cannot starve the daemon).
pub const REMOTE_RATE_BURST: u32 = 30;
/// Steady-state refill rate per second per remote host (M209 T3).
pub const REMOTE_RATE_REFILL_PER_SEC: u64 = 10;
/// Cap on concurrently rate-limited remote hosts (INV-13); over the cap the
/// stalest bucket is evicted (its next report starts a fresh budget).
pub const REMOTE_MAX_REMOTE_HOSTS: usize = 64;
/// Cap on a single ingress frame (INV-10): the reporter writes one bounded
/// JSON line; anything larger is refused before it is parsed.
const MAX_FRAME_BYTES: usize = 64 * 1024;
/// Backoff on an accept error (H-020: never spin-log a dying socket).
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);

/// One per-remote-host token bucket (M209 T3): [`REMOTE_RATE_BURST`] reports
/// at once, [`REMOTE_RATE_REFILL_PER_SEC`] per second steady state.
#[derive(Debug, Clone)]
struct TokenBucket {
    tokens: u32,
    last_ms: u64,
}

impl TokenBucket {
    fn new(now_ms: u64) -> Self {
        Self {
            tokens: REMOTE_RATE_BURST,
            last_ms: now_ms,
        }
    }

    /// Refills proportionally to the elapsed time, then consumes one token.
    fn take(&mut self, now_ms: u64) -> bool {
        let elapsed_ms = now_ms.saturating_sub(self.last_ms);
        let refill = u32::try_from(elapsed_ms.saturating_mul(REMOTE_RATE_REFILL_PER_SEC) / 1_000)
            .unwrap_or(u32::MAX);
        self.tokens = self.tokens.saturating_add(refill).min(REMOTE_RATE_BURST);
        self.last_ms = now_ms;
        if self.tokens > 0 {
            self.tokens -= 1;
            true
        } else {
            false
        }
    }
}

/// The bounded per-remote-host budget map (INV-13): stalest bucket evicted
/// over [`REMOTE_MAX_REMOTE_HOSTS`]. Lives on [`crate::state::DaemonState`]
/// so the registry actor mutates it alongside the ASP registry.
#[derive(Debug, Default)]
pub struct RemoteReporterRates {
    buckets: HashMap<RemoteHostId, TokenBucket>,
}

impl RemoteReporterRates {
    /// Consumes one report of `host`'s budget; `false` when limited.
    pub fn take(&mut self, host: &RemoteHostId, now_ms: u64) -> bool {
        if self.buckets.len() >= REMOTE_MAX_REMOTE_HOSTS
            && !self.buckets.contains_key(host)
            && let Some(stalest) = self
                .buckets
                .iter()
                .min_by_key(|(_, bucket)| bucket.last_ms)
                .map(|(host, _)| host.clone())
        {
            let _ = self.buckets.remove(&stalest); // INV-13 eviction; nothing to handle.
        }
        self.buckets
            .entry(host.clone())
            .or_insert_with(|| TokenBucket::new(now_ms))
            .take(now_ms)
    }
}

/// The wire frame a remote reporter writes over the forwarded socket (M209
/// T1): the host it claims, the capability token the operator minted, and the
/// standard ASP report payload.
#[derive(Debug, Deserialize)]
pub struct RemoteReportFrame {
    /// The claimed remote host id (normalized by the registry before lookup).
    pub host: String,
    /// The per-host capability token.
    pub token: String,
    /// The ASP report payload (identical to a local `asp.report`).
    pub report: AspReportParams,
}

impl RemoteReportFrame {
    /// Parses one JSON line into a frame, refusing oversized or malformed
    /// input before the actor ever sees it (INV-10).
    fn parse(line: &str) -> Result<Self, String> {
        serde_json::from_str(line)
            .map_err(|err| format!("E3004 remote frame is not valid JSON: {err}"))
    }
}

/// Spawns the remote-reporter ingress (M209 T1): binds `socket_path` (0600,
/// stale file removed), accepts one-frame connections, forwards each to the
/// registry actor and writes its reply back to the reporter. Returns when
/// `shutdown` fires or the listener is closed.
///
/// # Errors
///
/// Propagates a bind error (the daemon fails fast if the forwarded socket
/// cannot be opened — the operator's `[remote].enabled` is meaningless then).
pub async fn spawn_remote_ingress(
    socket_path: impl AsRef<Path>,
    registry: mpsc::UnboundedSender<RegistryMsg>,
    mut shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let socket_path = socket_path.as_ref().to_path_buf();
    // A stale socket file from a crashed daemon would block the bind; remove
    // it (best effort — a missing file is not an error).
    let _ = std::fs::remove_file(&socket_path); // stale socket cleanup; nothing to handle.
    let listener = UnixListener::bind(&socket_path).map_err(|err| {
        anyhow::anyhow!("binding remote ingress {}: {err}", socket_path.display())
    })?;
    // 0600: only the owning user may write reports (the run dir is already
    // 0700, M9 T2's transport-security posture carried to the forwarded socket).
    std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
        .map_err(|err| anyhow::anyhow!("chmod remote ingress {}: {err}", socket_path.display()))?;
    tracing::info!(socket = %socket_path.display(), "remote reporter ingress listening (M209)");
    loop {
        // The select returns the accept outcome (or breaks on shutdown) before
        // any body work runs, so no branch future is held across the backoff
        // `sleep` below — the listener future stays `Send` for `tokio::spawn`.
        let outcome = tokio::select! {
            biased;
            _ = shutdown.wait_for(|closed| *closed) => break,
            accept = listener.accept() => accept,
        };
        match outcome {
            Ok((stream, _)) => {
                let registry = registry.clone();
                tokio::spawn(handle_remote_conn(stream, registry));
            }
            Err(err) => {
                tracing::warn!(error = %err, "remote ingress accept failed; backing off");
                sleep(ACCEPT_BACKOFF).await;
            }
        }
    }
    // Clean shutdown removes the socket file so a restart rebinds cleanly.
    let _ = std::fs::remove_file(&socket_path); // shutdown cleanup; nothing to handle.
    Ok(())
}

/// Reads one bounded JSON line from the reporter, forwards it to the registry
/// actor and writes the actor's coded reply back (M209 T1).
async fn handle_remote_conn(stream: UnixStream, registry: mpsc::UnboundedSender<RegistryMsg>) {
    // Split the duplex stream so the read half can buffer a line while the
    // write half receives the coded reply.
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);
    let mut buf = Vec::new();
    if let Err(err) = reader.read_until(b'\n', &mut buf).await {
        // best-effort reply: the socket closes either way (M29 rationale)
        let _ = write_reply(
            &mut write_half,
            format!("E3004 remote frame read failed: {err}"),
        )
        .await; // best-effort reply; the socket closes either way.
        return;
    }
    if buf.len() > MAX_FRAME_BYTES {
        // best-effort reply: the socket closes either way (M29 rationale)
        let _ = write_reply(
            &mut write_half,
            format!("E3004 remote frame exceeds {MAX_FRAME_BYTES} bytes"),
        )
        .await; // INV-10 bound; nothing to handle on the best-effort reply.
        return;
    }
    let line = std::str::from_utf8(&buf).unwrap_or("").trim_end();
    let frame = match RemoteReportFrame::parse(line) {
        Ok(frame) => frame,
        Err(reply) => {
            let _ = write_reply(&mut write_half, reply).await; // malformed frame; nothing to handle.
            return;
        }
    };
    let host = RemoteHostId::new(&frame.host);
    let token = braid_model::remote_host::HostToken::new(&frame.token);
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    let msg = RegistryMsg::AspRemoteReport {
        host: host.clone(),
        token,
        params: frame.report,
        reply: reply_tx,
    };
    if registry.send(msg).is_err() {
        let _ = write_reply(&mut write_half, "E5001 daemon shutting down".to_string()).await; // actor gone; nothing to handle.
        return;
    }
    let reply: Result<braid_proto::v2::AspReportResult, String> = match reply_rx.await {
        Ok(outcome) => outcome,
        Err(_) => Err("E5001 the registry actor dropped the remote report".to_string()),
    };
    let wire = match reply {
        Ok(result) => serde_json::to_string(&result)
            .unwrap_or_else(|err| format!("E5001 encoding the report result failed: {err}")),
        Err(coded) => coded,
    };
    let _ = write_reply(&mut write_half, wire).await; // final reply; nothing to handle on close.
}

/// Writes one JSON line + newline to the reporter and flushes.
async fn write_reply<W>(stream: &mut W, line: String) -> std::io::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    stream.write_all(line.as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::{
        REMOTE_RATE_BURST, REMOTE_RATE_REFILL_PER_SEC, RemoteReportFrame, RemoteReporterRates,
        spawn_remote_ingress,
    };
    use crate::actors::registry_msg::RegistryMsg;
    use braid_model::remote_host::RemoteHostId;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;
    use tokio::sync::{mpsc, watch};

    /// M209 T3: the per-host bucket refills over time and caps the burst.
    #[test]
    fn remote_rate_bucket_refills_and_caps() {
        let mut rates = RemoteReporterRates::default();
        let host = RemoteHostId::new("buildbot.lab");
        let mut now = 1_000_u64;
        for _ in 0..REMOTE_RATE_BURST {
            assert!(rates.take(&host, now), "burst budget still available");
        }
        assert!(!rates.take(&host, now), "burst exhausted");
        // Advance enough to refill one token (1000 ms / refill 10/s => 10 tokens).
        now += 1_000;
        assert!(
            rates.take(&host, now),
            "one token refilled after {REMOTE_RATE_REFILL_PER_SEC}/s for 1s"
        );
    }

    /// M209 T3: distinct hosts get distinct buckets (one host's flood cannot
    /// starve another).
    #[test]
    fn remote_rate_buckets_are_per_host() {
        let mut rates = RemoteReporterRates::default();
        let a = RemoteHostId::new("buildbot.lab");
        let b = RemoteHostId::new("gpu-box");
        for _ in 0..REMOTE_RATE_BURST {
            assert!(rates.take(&a, 0));
        }
        assert!(!rates.take(&a, 0), "buildbot exhausted");
        assert!(rates.take(&b, 0), "gpu-box keeps its own budget");
    }

    /// M209 T1: a malformed frame is refused with a coded error before the
    /// registry actor is ever contacted.
    #[test]
    fn malformed_frame_is_refused_with_e3004() {
        let err = RemoteReportFrame::parse("{not json").expect_err("malformed JSON must fail");
        assert!(err.contains("E3004"), "the refusal is coded: {err}");
    }

    /// M209 T1: the ingress forwards a frame to the registry actor and writes
    /// its coded reply back to the reporter. A stub actor stands in for the
    /// registry so the transport is exercised end-to-end.
    #[tokio::test]
    async fn ingress_forwards_a_frame_and_returns_the_actor_reply() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("braid-remote.sock");
        let (tx, mut rx) = mpsc::unbounded_channel::<RegistryMsg>();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let listener = tokio::spawn(spawn_remote_ingress(socket.clone(), tx, shutdown_rx));

        // Stub registry actor: admit the frame and answer with a coded refusal.
        let actor = tokio::spawn(async move {
            let RegistryMsg::AspRemoteReport { host, reply, .. } =
                rx.recv().await.expect("the ingress forwarded a frame")
            else {
                panic!("expected AspRemoteReport");
            };
            assert_eq!(host.as_str(), "buildbot.lab");
            // test stub: the refused reply is the assertion's subject (M29 rationale)
            let _ = reply.send(Err("E2001 untrusted remote host (M209 A2)".to_string()));
        });

        // Reporter client: connect, send one JSON line, read the reply.
        // Retry briefly so the client connects after the listener binds.
        let mut stream = None;
        for _ in 0..20 {
            if let Ok(s) = UnixStream::connect(&socket).await {
                stream = Some(s);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut stream = stream.expect("connected to the remote ingress");
        let frame = serde_json::json!({
            "host": "buildbot.lab",
            "token": "tok-buildbot",
            "report": {
                "state": "working",
                "agent": "claude",
                "session_id": "remote-1",
            }
        });
        stream.write_all(format!("{frame}\n").as_bytes()).await?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await?;
        assert!(
            reply.contains("E2001"),
            "the actor's coded refusal round-trips: {reply}"
        );
        assert!(
            std::fs::metadata(&socket).is_ok_and(|m| m.permissions().mode() & 0o777 == 0o600),
            "the forwarded socket is 0600 (M9 posture)"
        );
        drop(shutdown_tx);
        listener.await??;
        actor.await?;
        Ok(())
    }
}
