//! Unix singleton-file locking (`flock`) — the only `libc` call site outside
//! the macOS modules, so the dependency-direction rule (M1 A2) holds.

use anyhow::Result;
use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::path::Path;

/// Takes an exclusive, non-blocking `flock` on `path`.
///
/// Returns the held lock file on success, or `None` when another process
/// already owns the lock (callers exit cleanly, as the daemon does for a
/// duplicate launch).
///
/// # Errors
///
/// Returns an error when the lock file cannot be opened.
pub fn try_singleton_lock(path: &Path) -> Result<Option<File>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 { Ok(Some(file)) } else { Ok(None) }
}

/// The effective user id of this process (M0 H-003 peer-credential check).
#[must_use]
pub fn process_uid() -> u32 {
    unsafe { libc::geteuid() }
}

/// Whether a connected peer's uid belongs to the current user (M0 H-003 /
/// INV-10: every IPC connection is peer-authenticated before any byte is
/// read).
#[must_use]
pub fn peer_uid_is_self(peer_uid: u32) -> bool {
    peer_uid == process_uid()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singleton_lock_is_exclusive_while_held() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("daemon.lock");
        let first = try_singleton_lock(&path)?;
        assert!(first.is_some(), "first lock must succeed");
        let second = try_singleton_lock(&path)?;
        assert!(second.is_none(), "second lock must be refused while held");
        drop(first);
        let third = try_singleton_lock(&path)?;
        assert!(third.is_some(), "lock is free again after release");
        Ok(())
    }
}
