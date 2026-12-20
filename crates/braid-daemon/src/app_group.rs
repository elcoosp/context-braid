//! M48 T1 — the Safari App Group rendezvous
//! (`docs/milestones/M48.md`): the daemon publishes its protocol-v2 socket
//! path into the app's App Group container so the sandboxed Safari Web
//! Extension process can resolve it.
//!
//! Plan line pinned here (quote for plan-fidelity):
//! - **M48 T1** — "…implement native messaging to the app/daemon through
//!   App Group + XPC/UDS bridge."
//!
//! Why the indirection: the daemon's socket lives in the private run dir
//! (H-003 / INV-10, `braid_model::default_run_dir`), which the extension
//! process — sandboxed into the app container — cannot see. The App Group
//! container (`group.com.contextbraid`, the id ADR 0020 already pins for
//! the Phase-D app family) is the one directory both processes share, so
//! the daemon drops a small `daemon.endpoint` JSON file there and the
//! Swift bridge (`safari-app/ContextBraid Extension/Bridge/DaemonLink.swift`)
//! reads it. The framing on the socket itself is unchanged: newline-
//! delimited v2 envelopes, the braid-host identity (ADR 0003).

use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The App Group id the container publishes the endpoint under. ADR 0020
/// pins `group.com.contextbraid` for the native app family (widgets and
/// the Safari extension share the group so every sandboxed process sees
/// the same rendezvous).
pub const APP_GROUP_ID: &str = "group.com.contextbraid";

/// The rendezvous file name inside the App Group container.
pub const ENDPOINT_FILE_NAME: &str = "daemon.endpoint";

/// The endpoint record the daemon publishes and the Safari bridge reads.
/// `protocol` is always `"v2"` today; the field rides so a future
/// protocol bump can retire stale endpoint files explicitly instead of
/// having old extensions dial a wire they cannot speak.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupEndpoint {
    /// Absolute path of the daemon's protocol-v2 Unix socket.
    pub socket_path: String,
    /// The protocol the socket speaks (`"v2"`, REQ-001).
    pub protocol: String,
    /// The serving daemon's crate version (M23 identity, display only).
    pub daemon_version: String,
}

/// The endpoint file path inside one App Group container root.
#[must_use]
pub fn endpoint_path(group_root: &Path) -> PathBuf {
    group_root.join(ENDPOINT_FILE_NAME)
}

/// The App Group container directory the daemon publishes into, when this
/// platform has one. macOS: `~/Library/Group Containers/<APP_GROUP_ID>`.
/// Every other platform returns `None` — the Safari container is a macOS
/// artifact, so the rendezvous is macOS-only and the daemon keeps its
/// single-socket world elsewhere (INV-10: nothing extra is created).
#[must_use]
pub fn default_group_container_dir() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    dirs::home_dir().map(|home| {
        home.join("Library")
            .join("Group Containers")
            .join(APP_GROUP_ID)
    })
}

/// Publishes the endpoint into the App Group container atomically: the
/// JSON is written to a sibling temp file (0600, INV-10) and renamed over
/// the endpoint, so a reader never observes a half-written path.
///
/// # Errors
///
/// Returns the I/O error when the container is missing or unwritable —
/// the caller decides whether the container is optional (it is: the
/// daemon serves every other client without it).
pub fn write_endpoint(group_root: &Path, endpoint: &GroupEndpoint) -> io::Result<()> {
    std::fs::create_dir_all(group_root)?;
    let path = endpoint_path(group_root);
    let tmp = group_root.join(format!(".{ENDPOINT_FILE_NAME}.tmp-{}", std::process::id()));
    {
        // The file holds a private socket path: owner-only from birth
        // (INV-10), the same posture as the run dir itself.
        let mut file = std::fs::File::create(&tmp)?;
        set_owner_only(&file)?;
        let payload = serde_json::to_string(endpoint)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        file.write_all(payload.as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Reads the endpoint back (the extension side of the rendezvous).
/// `Ok(None)` when no endpoint is published — the honest "no daemon
/// advertised here" state the bridge maps to its own unreachable reply
/// (INV-15) rather than guessing a socket path.
///
/// # Errors
///
/// Returns the I/O error when the endpoint exists but cannot be read or
/// parsed (a corrupt endpoint is surfaced, not silently ignored).
pub fn read_endpoint(group_root: &Path) -> io::Result<Option<GroupEndpoint>> {
    let path = endpoint_path(group_root);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Removes the rendezvous (daemon shutdown): a dead socket path must
/// never stay advertised. A missing endpoint is a no-op so the shutdown
/// path stays idempotent (INV-14).
///
/// # Errors
///
/// Returns the I/O error when an existing endpoint cannot be removed.
pub fn remove_endpoint(group_root: &Path) -> io::Result<()> {
    match std::fs::remove_file(endpoint_path(group_root)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Best-effort 0600 on platforms with the unix permission model; a
/// platform without it keeps the container's own access control (the
/// group container is already private to the app group).
fn set_owner_only(file: &std::fs::File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        // M29 T2 rationale: non-Unix builds have no permission bits to set;
        // the file binding is consumed only to silence the unused warning.
        let _ = file;
    }
    Ok(())
}
