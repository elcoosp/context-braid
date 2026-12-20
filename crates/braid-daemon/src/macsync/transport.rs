//! M207 transport (`docs/milestones/M207.md` T1/T3): the frame seam the
//! sync engines exchange, the in-process wire for tests and the
//! length-prefixed TCP wire for the local network, plus the discovery
//! contract the peers list rides.
//!
//! Frames are either the public handshake [`WireFrame::Hello`] or the
//! opaque [`WireFrame::Ciphertext`] — a network capture shows record
//! data only in ciphertext (A2). The in-process wire can duplicate
//! frames (T3's flaky-network mode); every engine consumer treats a
//! duplicated frame as an idempotent replay, never an error.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// One wire frame. `Hello` is the public handshake (device id, pubkey,
/// PSK-bound signature); `Ciphertext` carries the sealed state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WireFrame {
    /// The handshake: identity key material and its PSK-bound signature.
    Hello {
        /// The sender's device id.
        device_id: String,
        /// The sender's Ed25519 public key bytes.
        pubkey: Vec<u8>,
        /// The Ed25519 signature over the PSK-bound transcript.
        signature: Vec<u8>,
    },
    /// One sealed state batch (A2: opaque to anyone unpaired).
    Ciphertext {
        /// The frame's sequence number (the AEAD's nonce/AAD input).
        seq: u64,
        /// The sealed bytes.
        payload: Vec<u8>,
    },
}

/// The frame seam one engine drives against its peer.
pub trait SyncWire {
    /// Sends one frame (append-only; the wire may duplicate it — T3).
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's side is gone.
    fn send(&mut self, frame: WireFrame) -> Result<()>;

    /// Receives one frame, blocking until one arrives.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's side is gone.
    fn receive(&mut self) -> Result<WireFrame>;

    /// Receives one frame without blocking (`None` when the queue is
    /// empty) — the drain used to absorb duplicated frames (T3).
    ///
    /// # Errors
    ///
    /// Returns an error when the peer's side is gone.
    fn try_receive(&mut self) -> Result<Option<WireFrame>>;
}

/// The shared queue pair behind [`InProcessWire::ends`]. `capture` is
/// the shared network-capture log both directions append to (A2).
struct WireSide {
    queue: Mutex<WireQueue>,
    signal: Condvar,
    capture: Arc<Mutex<Vec<WireFrame>>>,
}

#[derive(Default)]
struct WireQueue {
    frames: VecDeque<WireFrame>,
    closed: bool,
}

/// The in-process wire (the M24 test double): two directional queues
/// with an optional duplication mode and a capture log.
pub struct InProcessWire {
    a_to_b: WireSide,
    b_to_a: WireSide,
    duplication: bool,
    /// The same buffer the sides' `capture` handles append to — a
    /// separate mutex here made `captured_frames` read a buffer nothing
    /// ever wrote (the A2 capture was always empty).
    captured: Arc<Mutex<Vec<WireFrame>>>,
}

impl InProcessWire {
    /// Builds a clean wire.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The flaky-network mode (T3): every frame crosses twice.
    #[must_use]
    pub fn with_duplication(self: Arc<Self>) -> Arc<Self> {
        let mut wire = self;
        if let Some(inner) = Arc::get_mut(&mut wire) {
            inner.duplication = true;
        }
        wire
    }

    /// The two ends: the tuple's first end talks into `a_to_b` and reads
    /// from `b_to_a` (the initiator's view).
    #[must_use]
    pub fn ends(wire: &Arc<Self>) -> (InProcessEnd<'_>, InProcessEnd<'_>) {
        (
            InProcessEnd {
                outbound: &wire.a_to_b,
                inbound: &wire.b_to_a,
                duplication: wire.duplication,
            },
            InProcessEnd {
                outbound: &wire.b_to_a,
                inbound: &wire.a_to_b,
                duplication: wire.duplication,
            },
        )
    }

    /// Every frame that crossed the wire in order (the A2 "network
    /// capture").
    ///
    /// # Panics
    ///
    /// Never (the capture mutex is only poisoned by a panicked test
    /// thread, which fails the test anyway).
    #[must_use]
    pub fn captured_frames(&self) -> Vec<WireFrame> {
        // A poisoned capture lock means a panicked test thread; the
        // capture is best-effort by contract, so an empty capture is
        // the honest degraded answer (never a panic).
        self.captured.lock().map_or_default(|guard| guard.clone())
    }

    fn push(side: &WireSide, frame: WireFrame, duplication: bool) -> Result<()> {
        let mut queue = side
            .queue
            .lock()
            .map_err(|_| anyhow::anyhow!("the wire queue lock is poisoned"))?;
        if queue.closed {
            anyhow::bail!("the sync wire peer is gone");
        }
        side.capture
            .lock()
            .map_err(|_| anyhow::anyhow!("the capture lock is poisoned"))?
            .push(frame.clone());
        queue.frames.push_back(frame.clone());
        if duplication {
            queue.frames.push_back(frame);
        }
        side.signal.notify_one();
        Ok(())
    }

    /// How long the blocking receive waits for a frame before declaring
    /// the peer unresponsive. The real transports error on connection
    /// close or a network failure; this double has no close signal a
    /// mid-round refusal can raise (the revoked peer's responder bails
    /// before replying), so the bounded wait is what turns that refusal
    /// into an initiator-side error instead of a deadlock.
    const UNRESPONSIVE_PEER: Duration = Duration::from_secs(2);

    fn pull(side: &WireSide, block: bool) -> Result<Option<WireFrame>> {
        let mut queue = side
            .queue
            .lock()
            .map_err(|_| anyhow::anyhow!("the wire queue lock is poisoned"))?;
        if !block && queue.frames.is_empty() {
            return Ok(None);
        }
        while queue.frames.is_empty() {
            if queue.closed {
                anyhow::bail!("the sync wire peer is gone");
            }
            if !block {
                return Ok(None);
            }
            let (woken, timed_out) = side
                .signal
                .wait_timeout(queue, Self::UNRESPONSIVE_PEER)
                .map_err(|_| anyhow::anyhow!("sync wire state poisoned"))?;
            queue = woken;
            if timed_out.timed_out() && queue.frames.is_empty() {
                anyhow::bail!("the sync wire peer is unresponsive");
            }
        }
        Ok(queue.frames.pop_front())
    }
}

impl Default for InProcessWire {
    fn default() -> Self {
        let capture = Arc::new(Mutex::new(Vec::new()));
        Self {
            a_to_b: WireSide {
                queue: Mutex::new(WireQueue::default()),
                signal: Condvar::new(),
                capture: Arc::clone(&capture),
            },
            b_to_a: WireSide {
                queue: Mutex::new(WireQueue::default()),
                signal: Condvar::new(),
                capture: Arc::clone(&capture),
            },
            duplication: false,
            captured: capture,
        }
    }
}

/// One end of the in-process wire (borrows the shared queues).
pub struct InProcessEnd<'a> {
    outbound: &'a WireSide,
    inbound: &'a WireSide,
    duplication: bool,
}

impl SyncWire for InProcessEnd<'_> {
    fn send(&mut self, frame: WireFrame) -> Result<()> {
        InProcessWire::push(self.outbound, frame, self.duplication)
    }

    fn receive(&mut self) -> Result<WireFrame> {
        InProcessWire::pull(self.inbound, true)?
            .ok_or_else(|| anyhow::anyhow!("the sync wire closed"))
    }

    fn try_receive(&mut self) -> Result<Option<WireFrame>> {
        InProcessWire::pull(self.inbound, false)
    }
}

/// The local-network wire (T1): length-prefixed JSON frames over one
/// TCP stream. The daemon's peer listener wraps [`TcpSyncWire`] pairs
/// per connection; the framing is a 4-byte big-endian length followed
/// by the JSON frame.
pub struct TcpSyncWire {
    stream: std::net::TcpStream,
}

impl TcpSyncWire {
    /// Wraps one established stream.
    #[must_use]
    pub fn new(stream: std::net::TcpStream) -> Self {
        Self { stream }
    }

    fn read_exact(&mut self, count: usize) -> Result<Vec<u8>> {
        use std::io::Read as _;
        let mut buffer = vec![0_u8; count];
        self.stream.read_exact(&mut buffer)?;
        Ok(buffer)
    }
}

impl SyncWire for TcpSyncWire {
    fn send(&mut self, frame: WireFrame) -> Result<()> {
        use std::io::Write as _;
        let bytes = serde_json::to_vec(&frame).context("encoding a sync wire frame")?;
        let length = u32::try_from(bytes.len()).context("sync frame too large")?;
        self.stream.write_all(&length.to_be_bytes())?;
        self.stream.write_all(&bytes)?;
        self.stream.flush()?;
        Ok(())
    }

    fn receive(&mut self) -> Result<WireFrame> {
        let length_bytes = self.read_exact(4)?;
        let length = u32::from_be_bytes(
            length_bytes
                .try_into()
                .map_err(|_| anyhow::anyhow!("bad sync frame length"))?,
        ) as usize;
        let bytes = self.read_exact(length)?;
        serde_json::from_slice(&bytes).context("decoding a sync wire frame")
    }

    fn try_receive(&mut self) -> Result<Option<WireFrame>> {
        // A blocking stream cannot peek without consuming; the drain is
        // an in-process concern (T3), so TCP yields None when there is
        // nothing buffered by the OS yet is never called in that mode.
        Ok(None)
    }
}
