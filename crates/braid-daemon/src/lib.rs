//! `braidd` daemon library: session state, dashboard building, notification
//! policy, the Raycast menu-bar refresh hook and the Unix-socket IPC server.
//!
//! Split out of the former `crates/braid/src/main.rs` by the workspace
//! restructure (`docs/milestones/M1.md`). Per `docs/milestones/M2.md` the
//! platform capabilities are injected into [`DaemonState`] as `Arc<dyn …>`
//! handles, so every policy path here is testable with `FakePlatform` and no
//! `#[cfg(test)]` stubs remain.

pub mod commands;
pub mod dispatch;
pub mod drop_inbox;
pub mod menubar;
pub mod server;
pub mod state;
pub mod sync;

pub use dispatch::dispatch_ipc_message;
pub use server::run_daemon;
pub use state::{DaemonState, dashboard_offlock};
pub use sync::process_sync_tabs;
