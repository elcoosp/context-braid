//! `braid-drop-relay` — the optional self-hosted Drop relay (M138,
//! `docs/milestones/M138.md`).
//!
//! A tiny, auditable HTTP relay a person can run on their own machine (or
//! Cloudflare/Fly account) so sandboxed agents that can reach arbitrary
//! HTTPS endpoints but not GitHub uploads can still deliver one-time,
//! end-to-end-encrypted archives. `ContextBraid` itself stays zero-cloud:
//! the relay is user-owned, optional, and stores only opaque bytes.
//!
//! The crate is a library + a deployable binary ([`bin/braid-drop-relay.rs`]):
//!
//! - [`token::OneTimeUploadToken`] — the signed one-time upload URL the
//!   daemon mints and the relay verifies (T2).
//! - [`relay::DropRelay`] — the in-memory store and the pure
//!   [`DropRelay::handle_request`] dispatcher (T1, A2).
//! - [`http::serve`] — the minimal HTTP/1.1 framing over a tokio
//!   `TcpListener`.
//!
//! See `docs/drop-relay/` for deployment, threat-model, privacy and cost
//! notes, and `docs/drop-relay/security-review.md` for the A3 checklist.

pub mod http;
pub mod relay;
pub mod token;

pub use relay::{DEFAULT_MAX_BYTES, DEFAULT_TTL_MS, DropRelay, RelayListingEntry, RelayResponse};
pub use token::{MAX_UPLOAD_TOKEN_TTL_MS, OneTimeUploadToken, VerifiedUploadToken};
