//! Platform filesystem primitives (M20 T1): the atomic directory exchange
//! the installer's transactional swap needs, implemented with
//! `renameat2(RENAME_EXCHANGE)` where the platform provides it and reported
//! as unsupported elsewhere (the caller falls back to the two-rename dance
//! with self-heal). Platform-specific syscalls belong behind the platform
//! seam (D-01), not in feature crates.

#[cfg(target_os = "linux")]
use anyhow::Context as _;
use anyhow::Result;
use std::path::Path;

/// Atomically exchanges two directory entries via
/// `renameat2(RENAME_EXCHANGE)`. Returns `Ok(false)` when the platform or
/// filesystem does not support the call.
///
/// # Errors
///
/// Returns an error for path encoding problems or syscall failures other
/// than "unsupported".
pub fn exchange_dirs(a: &Path, b: &Path) -> Result<bool> {
    #[cfg(target_os = "linux")]
    {
        // renameat2 takes NUL-terminated C strings.
        let a_c = std::ffi::CString::new(a.as_os_str().as_encoded_bytes()).map_err(|err| {
            anyhow::anyhow!("path {} contains an interior NUL: {err}", a.display())
        })?;
        let b_c = std::ffi::CString::new(b.as_os_str().as_encoded_bytes()).map_err(|err| {
            anyhow::anyhow!("path {} contains an interior NUL: {err}", b.display())
        })?;
        // SAFETY: both CString pointers are valid NUL-terminated paths for
        // the duration of the call; renameat2 does not retain them and only
        // swaps the two directory entries.
        let rc = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                a_c.as_ptr(),
                libc::AT_FDCWD,
                b_c.as_ptr(),
                libc::RENAME_EXCHANGE,
            )
        };
        if rc == 0 {
            return Ok(true);
        }
        let err = std::io::Error::last_os_error();
        let unsupported = err.raw_os_error() == Some(libc::EINVAL)
            || err.raw_os_error() == Some(libc::ENOSYS)
            || err.raw_os_error() == Some(libc::ENOTTY);
        if !unsupported {
            return Err(err).with_context(|| {
                format!("atomically exchanging {} with {}", a.display(), b.display())
            });
        }
        // Kernel or filesystem without RENAME_EXCHANGE.
        Ok(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (a, b); // deliberately unused binding; nothing to handle.
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::exchange_dirs;
    use std::fs;

    /// The exchange swaps two directory trees in place; when the platform
    /// lacks `RENAME_EXCHANGE` the call reports `false` instead of failing.
    #[test]
    fn exchange_swaps_two_directories_or_reports_unsupported() -> anyhow::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("braid-platform-fsx-")
            .tempdir()?;
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::create_dir_all(&a)?;
        fs::create_dir_all(&b)?;
        fs::write(a.join("marker"), b"alpha")?;
        fs::write(b.join("marker"), b"beta")?;
        let exchanged = exchange_dirs(&a, &b)?;
        if exchanged {
            assert_eq!(fs::read(a.join("marker"))?, b"beta");
            assert_eq!(fs::read(b.join("marker"))?, b"alpha");
        }
        Ok(())
    }
}
