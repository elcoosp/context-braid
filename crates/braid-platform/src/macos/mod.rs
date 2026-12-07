//! Shared helpers for the macOS implementation modules.

use std::process::Command;

/// Spawns `cmd` with all standard streams detached and reaps it on a helper
/// thread so callers never block or leak zombie processes.
pub(crate) fn spawn_and_reap(mut cmd: Command) {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Ok(mut child) = cmd.spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

pub mod appkit;
pub mod ax;
pub mod cg;
pub mod keychain;
pub mod libproc;
pub mod notify;
pub mod permissions;
pub mod workspace;
