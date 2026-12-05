//! Linux `/proc` implementation of the M53 process sweep
//! (`docs/milestones/M53.md` T1): the platform-independent verification
//! vehicle for the `ProcessTable::snapshot` contract. Every field comes from
//! the same-user-readable procfs files (`stat`, `cmdline`, `exe`, `cwd`,
//! `fd/0`, `status`), so the sweep needs no privileges beyond the daemon's
//! own user — no Full Disk Access equivalent, no Accessibility (M53 A3).
//!
//! macOS runs the libproc sweep in [`crate::macos::libproc`]; the fake used
//! by deterministic tests lives in [`crate::fake`].

use crate::traits::{ProcessSample, ProcessTable};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

/// `/proc`-backed process table (Linux only, like the `SO_PEERCRED` branch of
/// [`crate::unix::peer_pid`]).
#[derive(Default)]
pub struct LinuxProcTable {
    snapshot_calls: AtomicU64,
}

impl LinuxProcTable {
    /// Creates the table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of sweeps performed (observability in tests/benches).
    #[must_use]
    pub fn snapshot_calls(&self) -> u64 {
        self.snapshot_calls.load(Ordering::SeqCst)
    }
}

impl ProcessTable for LinuxProcTable {
    fn running_pids_for_bundle(&self, _bundle_id: &str) -> Vec<i32> {
        // Bundle ids are a macOS application concept; on Linux the answer is
        // always empty (M53 T1 keeps the bundle seam macOS-only).
        Vec::new()
    }

    fn find_running_app_pid(&self, _bundle_id: &str) -> Option<i32> {
        None
    }

    fn snapshot(&self) -> Vec<ProcessSample> {
        self.snapshot_calls.fetch_add(1, Ordering::SeqCst);
        let mut samples = Vec::new();
        let Ok(entries) = fs::read_dir("/proc") else {
            return samples;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(pid) = file_name.to_string_lossy().parse::<u32>().ok() else {
                continue;
            };
            if let Some(sample) = read_sample(pid) {
                samples.push(sample);
            }
        }
        samples
    }
}

/// Reads one process from procfs; `None` when it vanished mid-sweep or a
/// required file is unreadable.
fn read_sample(pid: u32) -> Option<ProcessSample> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (parent_pid, tty_nr) = parse_stat(&stat)?;

    let cwd = fs::read_link(format!("/proc/{pid}/cwd")).ok();
    let exe_path = fs::read_link(format!("/proc/{pid}/exe")).ok();
    let args = match fs::read_to_string(format!("/proc/{pid}/cmdline")) {
        Ok(raw) => raw
            .split('\0')
            .filter(|arg| !arg.is_empty())
            .map(String::from)
            .collect::<Vec<_>>(),
        Err(_) => Vec::new(),
    };
    let uid = read_uid(pid)?;
    let tty = read_tty(pid, tty_nr);

    Some(ProcessSample {
        pid,
        ppid: parent_pid,
        uid,
        exe_path,
        args,
        cwd,
        tty,
    })
}

/// Parses `ppid` and the raw `tty_nr` device number out of
/// `/proc/<pid>/stat`. The `comm` field may contain spaces and parentheses,
/// so everything after the *last* `)` is the fixed field tail (field layout:
/// `state ppid pgrp session tty_nr …`).
fn parse_stat(stat: &str) -> Option<(u32, u64)> {
    let tail = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .collect::<Vec<_>>();
    let ppid = tail.get(1)?.parse::<u32>().ok()?;
    let tty_nr = tail.get(4)?.parse::<u64>().ok()?;
    Some((ppid, tty_nr))
}

/// Real user id from the `Uid:` line of `/proc/<pid>/status`.
fn read_uid(pid: u32) -> Option<u32> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let fields = rest.split_whitespace().collect::<Vec<_>>();
            return fields.first()?.parse::<u32>().ok();
        }
    }
    None
}

/// Terminal device path for `fd 0` when it points at a tty. `tty_nr` from
/// the stat line guards the cheap `readlink` (kernel threads have 0).
fn read_tty(pid: u32, tty_nr: u64) -> Option<String> {
    if tty_nr == 0 {
        return None;
    }
    let link = fs::read_link(format!("/proc/{pid}/fd/0")).ok()?;
    let text = link.to_string_lossy();
    if text.starts_with("/dev/pts/") || text.starts_with("/dev/tty") {
        Some(text.into_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;

    #[test]
    fn snapshot_reports_the_current_process() {
        let table = LinuxProcTable::new();
        let samples = table.snapshot();
        assert!(!samples.is_empty(), "the running system has processes");
        let pid = std::process::id();
        assert!(
            samples.iter().any(|sample| sample.pid == pid),
            "the test process itself must be visible in the sweep"
        );
        let Some(myself) = samples.iter().find(|sample| sample.pid == pid) else {
            return;
        };
        assert_eq!(
            myself.exe_path.as_deref(),
            std::env::current_exe().ok().as_deref(),
            "exe path comes from /proc/<pid>/exe"
        );
        assert_eq!(
            myself.cwd.as_deref(),
            std::env::current_dir().ok().as_deref(),
            "cwd comes from /proc/<pid>/cwd"
        );
        assert_eq!(
            myself.uid,
            crate::unix::process_uid(),
            "owner uid comes from /proc/<pid>/status"
        );
        assert!(
            !myself.args.is_empty(),
            "argv is readable for same-user processes"
        );
        assert!(table.snapshot_calls() >= 1, "sweeps are counted");
    }

    #[test]
    fn parse_stat_handles_spaces_inside_the_comm_field() {
        let line = "1024 (Chrome_RenderWor) S 999 1024 1024 34816 1024 0 ...";
        assert_eq!(parse_stat(line), Some((999, 34816)));
        assert_eq!(parse_stat("1 (kernel thread) S 0 1 1 0 -1"), Some((0, 0)));
        assert_eq!(parse_stat("broken line"), None);
    }

    #[test]
    fn bundle_lookups_stay_macos_only() {
        let table = LinuxProcTable::new();
        assert_eq!(
            table.running_pids_for_bundle("com.example.app"),
            Vec::<i32>::new()
        );
        assert_eq!(table.find_running_app_pid("com.example.app"), None);
    }

    #[test]
    fn tty_read_rejects_non_terminal_fds() {
        // tty_nr == 0 short-circuits (kernel threads, daemons without a tty).
        assert_eq!(read_tty(std::process::id(), 0), None);
    }

    /// The sample map keeps the sweep O(pids) with no cross-pid state.
    #[test]
    fn no_shared_state_between_sweeps() {
        let first = LinuxProcTable::new().snapshot();
        let second = LinuxProcTable::new().snapshot();
        let to_map = |samples: &[ProcessSample]| -> HashMap<u32, Option<PathBuf>> {
            samples
                .iter()
                .map(|sample| (sample.pid, sample.exe_path.clone()))
                .collect()
        };
        assert_eq!(to_map(&first), to_map(&second), "sweeps are independent");
    }
}
