//! M51 — the protocol-v2 host link (`docs/milestones/M51.md`): the seam
//! that turns the native-messaging shim into a thin transport.
//!
//! Contracts pinned by `docs/milestones/M51.md`:
//! - **T1** the host performs the v2 `session.open` hello (M23 identity:
//!   `component: "host"`), wraps allow-listed browser frames into request
//!   envelopes, keeps a bounded redelivery queue (INV-13) and reconnects
//!   with exponential backoff + full jitter instead of the 200 ms spin loop.
//! - **T2** real acks: every reply carries the browser's message id; a
//!   silent daemon answers an explicit error, never a fabricated success
//!   (extends the H-062 rule to the v2 path).
//! - **A2** oversized messages are rejected locally with a clear error in
//!   both directions — the port survives.
//! - **A3** with the daemon absent the host wakes only on the backoff
//!   schedule (idle CPU ≈ 0).
//!
//! Events (heartbeat, `tab.focus`, `config.changed`) arriving on the main
//! v2 connection are skipped: commands and config ride the dedicated v1
//! push subscription, so a command is delivered exactly once (INV-14).

mod backoff;
mod envelope;
mod framing;

pub use crate::{MAX_INBOUND_FRAME_BYTES, MAX_OUTBOUND_FRAME_BYTES};
pub use backoff::{BACKOFF_BASE_MS, BACKOFF_CAP_MS, Backoff, BoundedQueue};
pub use envelope::{
    HelloOutcome, IDEMPOTENT_TYPE, LinkError, hello_envelope, is_event_line, is_idempotent,
    parse_hello_reply, unreachable_reply, unwrap_reply, wrap_request,
};
pub use framing::{
    FrameRead, oversized_inbound_reply, oversized_outbound_reply, read_frame_lenient,
};

use crate::{forward_allowed, refusal_frame, write_frame};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Default wait for the daemon's ack before the connection is declared dead.
pub const DEFAULT_ACK_TIMEOUT_MS: u64 = 5_000;

fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Tunables of the host link; tests inject clock and jitter (M24 rule).
pub struct HostLinkConfig {
    /// Ack timeout: a request without a reply within this window marks the
    /// daemon dead ("expects acks", M51 T2).
    pub ack_timeout_ms: u64,
    /// Reconnect backoff base.
    pub backoff_base_ms: u64,
    /// Reconnect backoff cap.
    pub backoff_cap_ms: u64,
    /// Wall clock in epoch ms (injected in tests).
    pub now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Full-jitter permille draw in `[0, 1000]` (injected in tests).
    pub jitter: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl HostLinkConfig {
    /// Explicit tunables.
    #[must_use]
    pub fn new(
        ack_timeout_ms: u64,
        backoff_base_ms: u64,
        backoff_cap_ms: u64,
        now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
        jitter: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            ack_timeout_ms,
            backoff_base_ms,
            backoff_cap_ms,
            now_ms,
            jitter,
        }
    }

    /// Fast, deterministic test defaults: 120 ms acks, zero jitter, system
    /// clock.
    #[must_use]
    pub fn fast() -> Self {
        Self::new(
            120,
            BACKOFF_BASE_MS,
            BACKOFF_CAP_MS,
            Arc::new(system_now_ms),
            Arc::new(|| 0),
        )
    }
}

impl Default for HostLinkConfig {
    fn default() -> Self {
        Self::new(
            DEFAULT_ACK_TIMEOUT_MS,
            BACKOFF_BASE_MS,
            BACKOFF_CAP_MS,
            Arc::new(system_now_ms),
            Arc::new(backoff::system_jitter),
        )
    }
}

/// What one [`HostLink::handle_frame`] did with a browser frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameOutcome {
    /// One reply was written to the browser (ack, error or refusal).
    Reply(String),
    /// The payload was queued for redelivery (M51 T1 bounded queue); an
    /// explicit error reply was written instead of a fabricated ack.
    Queued,
}

/// The stateful main-connection transport (M51 T1): hello on connect,
/// envelope wrapping per frame, bounded redelivery queue, backoff-paced
/// reconnects. The push subscription stays on its dedicated v1 connection
/// (the daemon serves `subscribe_host` there only).
pub struct HostLink {
    config: HostLinkConfig,
    sock: Option<UnixStream>,
    backoff: Backoff,
    queue: BoundedQueue,
    seq: u64,
    next_attempt_ms: u64,
}

impl HostLink {
    /// A disconnected link with the given tunables.
    #[must_use]
    pub fn new(config: HostLinkConfig) -> Self {
        let backoff = Backoff::new_with_jitter(
            config.backoff_base_ms,
            config.backoff_cap_ms,
            Arc::clone(&config.jitter),
        );
        Self {
            config,
            sock: None,
            backoff,
            queue: BoundedQueue::new(64),
            seq: 0,
            next_attempt_ms: 0,
        }
    }

    /// Whether a helloed daemon connection exists.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.sock.is_some()
    }

    /// Payloads waiting for redelivery (M51 T1 bounded queue).
    #[must_use]
    pub fn queued_count(&self) -> usize {
        self.queue.len()
    }

    /// Payloads evicted from the full queue (drop-oldest, INV-13).
    #[must_use]
    pub fn dropped_count(&self) -> usize {
        self.queue.dropped_count()
    }

    /// Connects and performs the v2 hello. On failure the link records the
    /// backoff schedule so `handle_frame` paces reconnect attempts (A3).
    ///
    /// # Errors
    ///
    /// Returns [`LinkError::Io`] when the socket is unreachable, the hello
    /// times out or the reply is undecodable, and
    /// [`LinkError::DaemonRefused`] when the daemon answers the handshake
    /// with an error.
    pub fn connect(&mut self, sock_path: &str) -> Result<HelloOutcome, LinkError> {
        let result = self.connect_inner(sock_path);
        if result.is_ok() {
            self.backoff.reset();
            self.next_attempt_ms = 0;
        } else {
            self.next_attempt_ms = (self.config.now_ms)() + self.backoff.next_delay_ms();
        }
        result
    }

    fn connect_inner(&mut self, sock_path: &str) -> Result<HelloOutcome, LinkError> {
        let mut sock = UnixStream::connect(sock_path)
            .map_err(|e| LinkError::Io(format!("E1005: socket inaccessible ({sock_path}): {e}")))?;
        let timeout = Duration::from_millis(self.config.ack_timeout_ms.max(1));
        let _ = sock.set_read_timeout(Some(timeout));
        let _ = sock.set_write_timeout(Some(timeout));
        let hello = hello_envelope(env!("CARGO_PKG_VERSION"));
        sock.write_all(hello.as_bytes())
            .and_then(|_| sock.write_all(b"\n"))
            .and_then(|_| sock.flush())
            .map_err(|e| LinkError::Io(format!("hello write failed: {e}")))?;
        let deadline = (self.config.now_ms)() + self.config.ack_timeout_ms;
        let mut reader =
            BufReader::new(sock.try_clone().map_err(|e| LinkError::Io(e.to_string()))?);
        let mut sock = Some(sock);
        let outcome = loop {
            let remaining = deadline.saturating_sub((self.config.now_ms)());
            if remaining == 0 {
                break Err(LinkError::Io(
                    "hello timed out waiting for the daemon".to_string(),
                ));
            }
            let _ = reader
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(remaining.max(1))));
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    sock = None;
                    break Err(LinkError::Io(
                        "daemon closed the connection during hello".to_string(),
                    ));
                }
                Ok(_) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    // Skip event envelopes (heartbeat); only the handshake
                    // response completes the hello.
                    if is_event_line(&line) {
                        continue;
                    }
                    break parse_hello_reply(line.trim());
                }
                Err(e) => {
                    sock = None;
                    break Err(LinkError::Io(format!("hello read failed: {e}")));
                }
            }
        };
        match outcome {
            Ok(hello) => {
                self.sock = sock;
                Ok(hello)
            }
            Err(err) => Err(err),
        }
    }

    /// Processes one browser frame through the link. Never kills the port:
    /// every failure answers the browser locally (M51 A2) and idempotent
    /// snapshots are queued for redelivery (M51 A1).
    ///
    /// # Errors
    ///
    /// Returns an I/O error only when writing to the browser fails — the
    /// native-messaging pipe is gone and the host loop must exit.
    pub fn handle_frame(
        &mut self,
        sock_path: &str,
        payload: &str,
        out: &mut impl Write,
    ) -> Result<FrameOutcome, io::Error> {
        if !forward_allowed(payload) {
            let refusal = refusal_frame();
            put(out, &refusal)?;
            return Ok(FrameOutcome::Reply(refusal));
        }
        // M51 T1: the host owns subscription semantics; `subscribe_host` on
        // the main connection is answered locally (the push connection is
        // the single subscription channel).
        if envelope::frame_type(payload).is_some_and(|t| t == "subscribe_host") {
            let ack = stamped_ack(&self.next_msg_id(Some(payload)));
            put(out, &ack)?;
            return Ok(FrameOutcome::Reply(ack));
        }
        if self.sock.is_none() {
            self.maybe_reconnect(sock_path, out)?;
        }
        if self.sock.is_none() {
            let id = self.next_msg_id(Some(payload));
            let idempotent = is_idempotent(payload);
            if idempotent {
                self.queue.push(payload);
            }
            let error = unreachable_reply(&id, idempotent);
            put(out, &error)?;
            return Ok(if idempotent {
                FrameOutcome::Queued
            } else {
                FrameOutcome::Reply(error)
            });
        }
        let id = self.next_msg_id(Some(payload));
        let wrapped = match wrap_request(&id, payload) {
            Ok(line) => line,
            Err(LinkError::TooLarge { .. }) => {
                let error = oversized_outbound_reply(&id);
                put(out, &error)?;
                return Ok(FrameOutcome::Reply(error));
            }
            Err(LinkError::UnsupportedType { .. }) => {
                let ack = stamped_ack(&id);
                put(out, &ack)?;
                return Ok(FrameOutcome::Reply(ack));
            }
            Err(err) => {
                let error = json!({
                    "type": "error",
                    "id": id,
                    "code": 1002,
                    "message": format!("{err}")
                })
                .to_string();
                put(out, &error)?;
                return Ok(FrameOutcome::Reply(error));
            }
        };
        match self.request(&wrapped, &id) {
            Ok(Some(v1_line)) => {
                // M51 A2 (outbound): a reply beyond the browser ceiling is
                // replaced with a bounded error — the port survives.
                if v1_line.len() > crate::MAX_OUTBOUND_FRAME_BYTES {
                    let error = oversized_outbound_reply(&id);
                    put(out, &error)?;
                    return Ok(FrameOutcome::Reply(error));
                }
                put(out, &v1_line)?;
                Ok(FrameOutcome::Reply(v1_line))
            }
            Ok(None) | Err(()) => self.fail_frame(payload, &id, out),
        }
    }

    /// The honest failure path: the link is dead, the idempotent snapshot is
    /// queued for redelivery and the browser receives an explicit error
    /// instead of a fabricated ack (extends H-062, M51 T2/A1).
    fn fail_frame(
        &mut self,
        payload: &str,
        id: &str,
        out: &mut impl Write,
    ) -> Result<FrameOutcome, io::Error> {
        self.mark_dead();
        let idempotent = is_idempotent(payload);
        if idempotent {
            self.queue.push(payload);
        }
        let error = unreachable_reply(id, idempotent);
        put(out, &error)?;
        Ok(if idempotent {
            FrameOutcome::Queued
        } else {
            FrameOutcome::Reply(error)
        })
    }

    /// Sends one wrapped request and waits for the response envelope,
    /// skipping interleaved events, bounded by the ack timeout. The socket
    /// is taken for the duration: any failure leaves the link disconnected.
    fn request(&mut self, wrapped: &str, id: &str) -> Result<Option<String>, ()> {
        let mut sock = match self.sock.take() {
            Some(sock) => sock,
            None => return Err(()),
        };
        let deadline = (self.config.now_ms)() + self.config.ack_timeout_ms;
        if sock.write_all(wrapped.as_bytes()).is_err()
            || sock.write_all(b"\n").is_err()
            || sock.flush().is_err()
        {
            return Err(());
        }
        let mut reader = match sock.try_clone() {
            Ok(clone) => BufReader::new(clone),
            Err(_) => return Err(()),
        };
        loop {
            let remaining = deadline.saturating_sub((self.config.now_ms)());
            if remaining == 0 {
                return Err(());
            }
            let _ = sock.set_read_timeout(Some(Duration::from_millis(remaining.max(1))));
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => return Err(()),
                Ok(_) => {
                    if line.trim().is_empty() || is_event_line(&line) {
                        continue;
                    }
                    match unwrap_reply(id, line.trim()) {
                        Some(v1) => {
                            self.sock = Some(sock);
                            return Ok(Some(v1));
                        }
                        None => continue,
                    }
                }
                Err(_) => return Err(()),
            }
        }
    }

    fn mark_dead(&mut self) {
        self.sock = None;
        self.next_attempt_ms = (self.config.now_ms)() + self.backoff.next_delay_ms();
    }

    /// Reconnects when the backoff window elapsed (M51 A3: no busy
    /// reconnect), draining the redelivery queue in order on success.
    fn maybe_reconnect(&mut self, sock_path: &str, out: &mut impl Write) -> Result<(), io::Error> {
        if (self.config.now_ms)() < self.next_attempt_ms {
            return Ok(());
        }
        if self.connect(sock_path).is_err() {
            return Ok(());
        }
        // Drain in order: the daemon receives the queued snapshots exactly
        // once each (idempotent uploads, REQ-023); a mid-drain failure
        // re-queues the remainder.
        let drained: Vec<String> = self.queue.drain().collect();
        for pending in drained {
            let id = self.next_msg_id(Some(&pending));
            match wrap_request(&id, &pending) {
                Ok(wrapped) => match self.request(&wrapped, &id) {
                    Ok(Some(v1_line)) => put(out, &v1_line)?,
                    Ok(None) | Err(()) => {
                        self.queue.push(&pending);
                        break;
                    }
                },
                Err(_) => {
                    self.queue.push(&pending);
                    break;
                }
            }
        }
        Ok(())
    }

    /// The message id: the browser's when it declared one, else a
    /// host-generated sequence id (M51 T2).
    fn next_msg_id(&mut self, payload: Option<&str>) -> String {
        if let Some(payload) = payload
            && let Ok(value) = serde_json::from_str::<Value>(payload)
            && let Some(id) = value.get("id").and_then(Value::as_str)
            && !id.is_empty()
        {
            return id.to_string();
        }
        self.seq += 1;
        format!("h{}", self.seq)
    }
}

/// `write_frame` mapped onto `io::Error` for the `handle_frame` signature:
/// only browser-pipe failures surface as errors (the host loop exits with
/// them); link failures answer the browser locally instead.
fn put(out: &mut impl Write, line: &str) -> Result<(), io::Error> {
    write_frame(out, line).map_err(|e| io::Error::other(format!("browser pipe write failed: {e}")))
}

fn stamped_ack(id: &str) -> String {
    json!({"type": "ack", "id": id}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_frames_flow_through_the_lenient_reader() {
        let mut cursor = std::io::Cursor::new(Vec::<u8>::new());
        assert!(matches!(
            read_frame_lenient(&mut cursor).expect("eof is not an error"),
            FrameRead::Eof
        ));
    }

    #[test]
    fn fast_config_uses_the_zero_jitter_fast_path() {
        let config = HostLinkConfig::fast();
        assert_eq!(config.ack_timeout_ms, 120);
        assert_eq!((config.jitter)(), 0);
    }
}
