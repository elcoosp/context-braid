//! Unix singleton-file locking (`flock`) and peer-identity lookups — the only
//! `libc` call sites outside the macOS modules, so the dependency-direction
//! rule (M1 A2) holds. The peer identity helpers serve the M9 audit trail
//! (`docs/milestones/M9.md` T2).

use anyhow::Result;
use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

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

/// Free bytes available to unprivileged users on the filesystem holding
/// `path` (`statvfs.f_bavail × f_frsize`) — the M16 doctor disk-space check.
/// `None` when the filesystem cannot be stat'ed (caller reports `Skipped`).
#[cfg(unix)]
#[must_use]
pub fn available_bytes(path: &Path) -> Option<u64> {
    let cpath = std::ffi::CString::new(path.to_string_lossy().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(cpath.as_ptr(), std::ptr::from_mut(&mut stat)) };

    if rc != 0 {
        return None;
    }
    Some(u64::from(stat.f_bavail).saturating_mul(stat.f_frsize))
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

/// The pid of the process on the other end of a connected Unix socket
/// (M9 T2 audit): `SO_PEERCRED` on Linux, `LOCAL_PEERPID` on macOS. The fd
/// is borrowed; ownership is never taken. `None` when the platform cannot
/// report the pid.
#[must_use]
#[cfg(target_os = "linux")]
pub fn peer_pid(fd: std::os::fd::RawFd) -> Option<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>()).ok()?;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            std::ptr::addr_of_mut!(cred).cast::<libc::c_void>(),
            &raw mut len,
        )
    };
    if rc == 0 && cred.pid > 0 {
        u32::try_from(cred.pid).ok()
    } else {
        None
    }
}

/// macOS counterpart of [`peer_pid`] (`LOCAL_PEERPID`, M9 T2 audit).
#[must_use]
#[cfg(target_os = "macos")]
pub fn peer_pid(fd: std::os::fd::RawFd) -> Option<u32> {
    let mut pid: libc::pid_t = 0;
    let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::pid_t>()).ok()?;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            std::ptr::addr_of_mut!(pid).cast::<libc::c_void>(),
            &raw mut len,
        )
    };
    if rc == 0 && pid > 0 {
        u32::try_from(pid).ok()
    } else {
        None
    }
}

/// Other Unix flavors have no supported peer-pid lookup (M9 T2 audit stays
/// best-effort).
#[must_use]
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn peer_pid(_fd: std::os::fd::RawFd) -> Option<u32> {
    None
}

/// The invoked program name (argv[0] basename) of a peer process — on macOS
/// `proc_pidpath` resolves symlinks, so the shipped `braid-host` symlink
/// reports `braid`; `KERN_PROCARGS2` preserves the invoked name. Only
/// `argv[0]` is read; the remaining arguments are never inspected (privacy,
/// M53 A2). `None` when unavailable (Linux uses the resolved executable).
#[must_use]
pub fn peer_invoked_path(pid: Option<u32>) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let pid = pid?;
        let mut mib = [
            libc::CTL_KERN,
            libc::KERN_PROCARGS2,
            libc::c_int::try_from(pid).ok()?,
        ];
        let mut size: libc::size_t = 0;
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || size == 0 || size > 64 * 1024 {
            return None;
        }
        let mut buf = vec![0_u8; size];
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast::<libc::c_void>(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || size < 4 {
            return None;
        }
        // Layout: i32 argc, NUL-terminated exec path, NUL padding, argv[0].
        let mut index = 4_usize;
        let end = usize::try_from(size).ok()?;
        while index < end && buf[index] != 0 {
            index += 1;
        }
        while index < end && buf[index] == 0 {
            index += 1;
        }
        let start = index;
        while index < end && buf[index] != 0 {
            index += 1;
        }
        if index <= start {
            return None;
        }
        let argv0 = String::from_utf8_lossy(&buf[start..index]).into_owned();
        Some(argv0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        // non-macOS stub: the pid is unused on this platform
        let _ = pid;
        None
    }
}

/// Best-effort executable path of a peer process (M9 T2 audit): Linux
/// resolves the `/proc/<pid>/exe` symlink; macOS queries `proc_pidpath`.
/// `None` when the path cannot be resolved (exited peer, permissions,
/// unsupported platform).
#[must_use]
pub fn peer_executable_path(pid: Option<u32>) -> Option<PathBuf> {
    let pid = pid?;
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok()
    }
    #[cfg(target_os = "macos")]
    {
        // PROC_PIDPATHINFO_MAXSIZE convention (4 KiB path buffer).
        const PATH_BUF_LEN_C: libc::c_uint = 4_096;
        let mut buf = vec![0 as libc::c_char; PATH_BUF_LEN_C as usize];
        let written = unsafe {
            libc::proc_pidpath(
                libc::pid_t::try_from(pid).ok()?,
                buf.as_mut_ptr().cast::<libc::c_void>(),
                PATH_BUF_LEN_C,
            )
        };
        if written <= 0 {
            None
        } else {
            let len = usize::try_from(written).ok()?;
            let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), len) };
            Some(PathBuf::from(String::from_utf8_lossy(bytes).into_owned()))
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// The resource limits the M142/M154 scrubbed review tier applies (T1,
/// INV-13): bounded descriptors and a bounded write size, on top of the
/// wall-clock deadline. Lives here because `setrlimit` is a libc call and
/// the dependency-direction rule (M1 A2) reserves libc for this crate.
///
/// # Errors
///
/// Returns the `setrlimit` I/O error (callers treat the limits as
/// best-effort hardening and never abort the launch on them).
#[cfg(unix)]
pub fn apply_review_rlimits() -> Result<(), std::io::Error> {
    use libc::{rlimit, setrlimit};
    // SAFETY: `setrlimit` with constant limits carries no user data and
    // runs in the forked child before exec — the only way a child's
    // rlimits can be set (the documented reason for this one unsafe
    // block, M154 T1).
    let nofile = rlimit {
        rlim_cur: 256,
        rlim_max: 256,
    };
    let fsize = rlimit {
        rlim_cur: 256 * 1024 * 1024,
        rlim_max: 256 * 1024 * 1024,
    };
    // SAFETY: constant limits, no user data (see the block comment).
    unsafe {
        setrlimit(libc::RLIMIT_NOFILE, &raw const nofile);
        setrlimit(libc::RLIMIT_FSIZE, &raw const fsize);
    }
    Ok(())
}

/// Non-unix counterpart: no resource-limit hook.
#[cfg(not(unix))]
pub fn apply_review_rlimits() -> Result<(), std::io::Error> {
    Ok(())
}

/// The resource-limit hook the review launcher shares (T1; constants
/// only). Best effort: the limits are hardening, not a correctness
/// requirement; a failure to lower them never aborts the review launch.
pub fn apply_review_rlimits_public() {
    // best-effort hardening: lowering limits never aborts the launch (M29 T2)
    let _ = apply_review_rlimits();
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

/// Binds a Unix listener owner-only from creation: the process umask is
/// narrowed to `0o177` around the bind (process-global, serialized by a
/// mutex) and the socket is then chmod'd `0600` as a belt-and-braces check.
///
/// # Errors
///
/// Returns the OS error when the socket path cannot be bound or chmod'd.
pub fn bind_unix_listener_owner_only(
    path: &std::path::Path,
) -> std::io::Result<std::os::unix::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::{Mutex, OnceLock};

    static UMASK_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _guard = UMASK_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // SAFETY: umask is a pure process-global syscall; the mutex serializes
    // the window and the previous value is always restored.
    let previous = unsafe { libc::umask(0o177) };
    let bound = std::os::unix::net::UnixListener::bind(path);
    // SAFETY: restores the process umask captured above.
    unsafe { libc::umask(previous) };
    let listener = bound?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Sets the macOS quarantine xattr (`com.apple.quarantine`) on a downloaded
/// file, best effort. Off macOS (and on any failure) this is a no-op: the
/// archive stays fully validated by the inspection gate.
pub fn set_quarantine_xattr(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        let Ok(c_path) = CString::new(path.to_string_lossy().into_owned()) else {
            return;
        };
        const QUARANTINE: &[u8] = b"0083;67000000;ContextBraid;|134678";
        // SAFETY: valid NUL-terminated path, static attribute name and
        // buffer; the return code is intentionally ignored (best effort).
        let _ = unsafe {
            libc::setxattr(
                c_path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                QUARANTINE.as_ptr().cast(),
                QUARANTINE.len(),
                0,
                0,
            )
        };
    }
    #[cfg(not(target_os = "macos"))]
    {
        // non-macOS stub: the path is unused on this platform
        let _ = path;
    }
}
