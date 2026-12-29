//! libproc-based full-process sweep (M53 T1, `docs/milestones/M53.md`):
//! `proc_listpids` + `proc_pidinfo` (`PROC_PIDTBSDINFO` for pid/ppid/uid/tty
//! device, `PROC_PIDVNODEPATHINFO` for the cwd) and `proc_pidpath` for the
//! executable path, all through the `libc` crate's own Apple bindings so no
//! struct layout is hand-declared. Sweeps are read-only, same-uid-only in
//! effect (procfs-equivalent), and require neither Full Disk Access nor
//! Accessibility (M53 A3).

use crate::traits::ProcessSample;
use std::ffi::CStr;
use std::path::PathBuf;

/// `libproc.h` `PROC_ALL_PIDS` — enumerate every pid.
const PROC_ALL_PIDS: u32 = 1;

/// `MAXPATHLEN` (sys/syslimits.h): the cwd/path buffer size.
const MAXPATHLEN: usize = 1024;

unsafe extern "C" {
    /// `libproc.h`: `char *devname(dev_t dev, mode_t type)` — translates a
    /// device number to `/dev/…` (static buffer; copied out immediately).
    fn devname(dev: libc::dev_t, dev_type: libc::mode_t) -> *mut libc::c_char;
}

/// Converts a controlling-terminal device number to its `/dev/…` path.
/// `0` means "no controlling tty" and maps to `None`.
fn tty_path_from_dev(tty_dev: u32) -> Option<String> {
    if tty_dev == 0 {
        return None;
    }
    let dev = libc::dev_t::try_from(tty_dev).ok()?;
    // S_IFCHR (character device) is the only device class a tty can be.
    const S_IFCHR: libc::mode_t = 0o020000;
    let ptr = unsafe { devname(dev, S_IFCHR) };
    if ptr.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    if name.is_empty() {
        return None;
    }
    Some(format!("/dev/{name}"))
}

/// Executable path via `proc_pidpath` (same 4 KiB buffer convention as
/// [`crate::unix::peer_executable_path`]).
fn exe_path_for_pid(pid: u32) -> Option<PathBuf> {
    const PROC_PIDPATHINFO_MAXSIZE: u32 = 4_096;
    let mut buf = vec![0 as libc::c_char; PROC_PIDPATHINFO_MAXSIZE as usize];
    let written = unsafe {
        libc::proc_pidpath(
            libc::pid_t::try_from(pid).ok()?,
            buf.as_mut_ptr().cast::<libc::c_void>(),
            PROC_PIDPATHINFO_MAXSIZE,
        )
    };
    if written <= 0 {
        return None;
    }
    let len = usize::try_from(written).ok()?;
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), len) };
    Some(PathBuf::from(String::from_utf8_lossy(bytes).into_owned()))
}

/// Working directory via `PROC_PIDVNODEPATHINFO` (`pvi_cdir.vip_path`).
fn cwd_for_pid(pid: u32) -> Option<PathBuf> {
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let written = unsafe {
        libc::proc_pidinfo(
            libc::c_int::try_from(pid).ok()?,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            std::ptr::addr_of_mut!(info).cast::<libc::c_void>(),
            libc::c_int::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?,
        )
    };
    if written <= 0 {
        return None;
    }
    let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast::<libc::c_char>()) }
        .to_string_lossy()
        .into_owned();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

/// pid/ppid/uid/tty-device via `PROC_PIDTBSDINFO`.
fn bsd_info_for_pid(pid: u32) -> Option<(u32, u32, u32, u32)> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let written = unsafe {
        libc::proc_pidinfo(
            libc::c_int::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            std::ptr::addr_of_mut!(info).cast::<libc::c_void>(),
            libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?,
        )
    };
    if written <= 0 {
        return None;
    }
    Some((info.pbi_pid, info.pbi_ppid, info.pbi_uid, info.e_tdev))
}

/// Observed argv via `PROC_PIDARGSINFO`-equivalent: libc does not expose the
/// args flavor portably, and process arguments are matched transiently only
/// (M53 A2 privacy), so the macOS sweep keeps `args` empty and relies on the
/// executable-name signature paths — argv patterns stay a Linux/`/proc`
/// capability. Never persisted either way.
fn args_for_pid(_pid: u32) -> Vec<String> {
    Vec::new()
}

/// One full sweep of the macOS process table.
///
/// # Errors
///
/// Returns an error when the pid enumeration itself fails (the per-pid
/// lookups are best-effort and skip vanished processes).
pub fn snapshot_processes() -> std::io::Result<Vec<ProcessSample>> {
    // Two-pass sizing (libproc convention): call with an empty buffer to get
    // the needed byte count, then fetch the pid list.
    let bytes_needed = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
    if bytes_needed <= 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buffer: Vec<u8> =
        vec![0; usize::try_from(bytes_needed).unwrap_or(0) + std::mem::size_of::<libc::pid_t>()];
    let written = unsafe {
        libc::proc_listpids(
            PROC_ALL_PIDS,
            0,
            buffer.as_mut_ptr().cast::<libc::c_void>(),
            libc::c_int::try_from(buffer.len()).unwrap_or(0),
        )
    };
    if written <= 0 {
        return Err(std::io::Error::last_os_error());
    }
    let count = usize::try_from(written).unwrap_or(0) / std::mem::size_of::<libc::pid_t>();
    let mut pids: Vec<libc::pid_t> = Vec::with_capacity(count);
    for index in 0..count {
        let raw = unsafe { buffer.as_ptr().cast::<libc::pid_t>().add(index).read() };
        if raw > 0 {
            pids.push(raw);
        }
    }

    let mut samples = Vec::with_capacity(pids.len());
    for pid in pids {
        let pid_u32 = match u32::try_from(pid) {
            Ok(pid) => pid,
            Err(_) => continue,
        };
        let Some((found_pid, ppid, uid, tty_dev)) = bsd_info_for_pid(pid_u32) else {
            continue;
        };
        // A vanished process yields a placeholder record; require the
        // reported pid to still be the one we asked for.
        if found_pid != pid_u32 {
            continue;
        }
        samples.push(ProcessSample {
            pid: pid_u32,
            ppid,
            uid,
            exe_path: exe_path_for_pid(pid_u32),
            args: args_for_pid(pid_u32),
            cwd: cwd_for_pid(pid_u32),
            tty: tty_path_from_dev(tty_dev),
        });
    }
    Ok(samples)
}
