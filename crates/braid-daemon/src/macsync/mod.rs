//! The M207 multi-Mac sync engine (`docs/milestones/M207.md`): pairing
//! over a short code, an encrypted peer channel and conflict-free
//! replication of settings, bindings, prompts and rules — no cloud.
//!
//! > **T1.** Device pairing via QR/short code with Noise/mTLS; Bonjour
//! > discovery; conflict-free replication for settings, bindings,
//! > prompts, rules (CRDT or last-writer-wins by key with vector
//! > clocks).
//! > **T2.** Explicit scopes: never sync sessions, artifacts or logs;
//! > per-category toggles; revoke devices.
//! > **T3.** Resilience and tests under flaky networks, clock skew,
//! > simultaneous edits.
//!
//! ## Layout
//!
//! - [`pairing`] — the short-code → pre-shared-secret derivation
//!   (HKDF-SHA256, zeroized) and the Ed25519 device identity; the
//!   handshake transcript binds the PSK, so only paired peers derive
//!   session keys (A2).
//! - [`session`] — the per-round ChaCha20Poly1305 channel (direction-
//!   split keys, sequence nonces).
//! - [`transport`] — the [`SyncWire`](transport::SyncWire) frame seam
//!   (in-process for tests, length-prefixed TCP on the wire) and the
//!   discovery contract.
//! - [`engine`] — the [`SyncEngine`](engine::SyncEngine): anti-entropy
//!   rounds over the [`braid_model::sync`] LWW-by-key merge (A1),
//!   revocation (A1/T2) and per-category toggles (T2).
//!
//! Scope (T2): the syncable catalogue is
//! [`SyncCategory::syncable`](braid_model::sync::SyncCategory::syncable)
//! — settings, bindings, prompts, rules. Sessions, artifacts and logs
//! have no category and are unrepresentable; the engine filters every
//! round by the store's per-category toggles on both the send and the
//! receive side.

pub mod engine;
pub mod pairing;
/// The engine-facing re-export of the pure domain types
/// (`braid_model::sync`): categories, records, clocks and the LWW merge.
pub mod record {
    pub use braid_model::sync::{
        merge_records, MergeWinner, SyncCategory, SyncRecord, VectorClock,
    };
}
pub mod session;
pub mod transport;
