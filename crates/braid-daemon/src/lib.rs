//! `braidd` daemon library: session state, dashboard building, notification
//! policy, the Raycast menu-bar refresh hook and the Unix-socket IPC server.
//!
//! Split out of the former `crates/braid/src/main.rs` by the workspace
//! restructure (`docs/milestones/M1.md`). Per `docs/milestones/M2.md` the
//! platform capabilities are injected into [`DaemonState`] as `Arc<dyn …>`
//! handles, so every policy path here is testable with `FakePlatform` and no
//! `#[cfg(test)]` stubs remain.
//!
//! Since M7 (`docs/milestones/M7.md`) the socket serves both wire modes on
//! one listener: the protocol v2 envelope router (`protocol_v2`, the M5/M6
//! contract) and the legacy v1 shim, selected per connection by the first
//! line (`docs/protocol/v2.md` §8).

pub mod codec;
pub mod commands;
pub mod dispatch;
pub mod drop_inbox;
pub mod menubar;
pub mod protocol_v2;
pub mod server;
pub mod state;
pub mod subscription;
pub mod sync;

pub use dispatch::dispatch_ipc_message;
pub use protocol_v2::SessionConfig;
pub use server::run_daemon;
pub use state::{DaemonState, dashboard_offlock};
pub use sync::process_sync_tabs;
