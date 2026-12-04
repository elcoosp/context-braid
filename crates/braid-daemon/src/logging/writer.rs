//! The M15 T1 rotating log writer: size+age rotation over a private log
//! directory with a hard total-footprint budget (M15 A2).
//!
//! `tracing-appender` provides the asynchronous non-blocking worker (the
//! writer returned by [`crate::logging::build`] is wrapped in it); its
//! built-in `RollingFileAppender` rotates by age only, so size rotation and
//! the total-budget pruning are implemented here on top of plain files —
//! deterministic, testable, and dependency-free.
//!
//! Naming: the active file is `braidd.log`; rolls become
//! `braidd.log.<YYYYMMDD>-<HHMMSS>` (age visible in the name, sort order
//! equals time order). A day change also rolls the file (age rotation).

use super::timeutil::{civil_from_days, day_index, now_ms, seconds_of_day};
use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing_subscriber::fmt::writer::MakeWriter;

/// The active log file name inside the log directory.
pub const ACTIVE_LOG_NAME: &str = "braidd.log";
/// Every log artifact starts with this prefix (current file and rolls).
pub const LOG_FILE_PREFIX: &str = "braidd.log";

/// Creates the private log directory (0700) if missing and force-chmods it.
///
/// # Errors
///
/// Returns an error when the directory cannot be created or its mode set.
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating log directory {}", dir.display()))?;
    let mut perms = fs::metadata(dir)?.permissions();
    perms.set_mode(0o700);
    fs::set_permissions(dir, perms)?;
    Ok(())
}

/// Opens (or appends to) the active log file with 0600 permissions.
fn open_active_file(dir: &Path) -> Result<File> {
    let path = dir.join(ACTIVE_LOG_NAME);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("opening log file {}", path.display()))?;
    let mut perms = fs::metadata(&path)?.permissions();
    perms.set_mode(0o600);
    fs::set_permissions(&path, perms)?;
    Ok(file)
}

/// The prunable budget: the A2 cap minus one rotation's worth of headroom —
/// the active file cannot be pruned while it is open, so reserving room for
/// it keeps the true total footprint (rolls + active) within the cap.
fn budget_with_headroom(max_total_bytes: u64, rotation_size_bytes: u64) -> u64 {
    max_total_bytes.saturating_sub(rotation_size_bytes)
}

/// Rolled log files (everything matching the prefix except the active file).
fn roll_paths(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|p| p.is_file())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(LOG_FILE_PREFIX))
                })
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy() != ACTIVE_LOG_NAME)
                })
                .collect()
        },
    )
}

/// Epoch seconds for a file's modified time (`i64::MIN` when unknowable —
/// such files sort as oldest and are pruned first).
fn mtime_secs(path: &Path) -> i64 {
    path.metadata()
        .ok()
        .and_then(|meta| meta.modified().ok())
        .map_or(i64::MIN, |t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .map_or(i64::MIN, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        })
}

/// Enforces the M15 A2 total-footprint cap: deletes the oldest *rolled*
/// files until the directory is within `max_bytes`. The active file is never
/// deleted (it is open for append); rolls are the prunable surface.
///
/// # Errors
///
/// Returns an error only when a deletion fails after the directory could be
/// read; a missing directory yields `Ok` (nothing to prune).
pub fn enforce_total_budget(dir: &Path, max_bytes: u64) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<(i64, PathBuf, u64)> = roll_paths(dir)
        .into_iter()
        .filter_map(|p| {
            let len = p.metadata().ok()?.len();
            Some((mtime_secs(&p), p, len))
        })
        .collect();
    let total: u64 = entries.iter().map(|(_, _, len)| *len).sum();
    if total <= max_bytes {
        return Ok(());
    }
    // Oldest first; the path breaks ties deterministically.
    entries.sort();
    let mut running = total;
    for (_, path, len) in entries {
        if running <= max_bytes {
            break;
        }
        fs::remove_file(&path).with_context(|| format!("pruning log roll {}", path.display()))?;
        running -= len;
    }
    Ok(())
}

struct RotateState {
    file: File,
    day: i64,
}

/// A `MakeWriter` over the active log file that rolls on size overflow or
/// day change, then prunes to the configured budget.
pub struct RotatingWriter {
    dir: PathBuf,
    rotation_size_bytes: u64,
    max_total_bytes: u64,
    state: Mutex<RotateState>,
}

impl RotatingWriter {
    /// Prepares the directory, enforces the budget up front and opens the
    /// active file.
    ///
    /// # Errors
    ///
    /// Returns an error when the directory or the active file cannot be
    /// created (the daemon then refuses to start with an unusable log dir).
    pub fn new(dir: &Path, rotation_size_bytes: u64, max_total_bytes: u64) -> Result<Self> {
        ensure_private_dir(dir)?;
        enforce_total_budget(
            dir,
            budget_with_headroom(max_total_bytes, rotation_size_bytes),
        )?;
        let file = open_active_file(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            rotation_size_bytes: rotation_size_bytes.max(1),
            max_total_bytes,
            state: Mutex::new(RotateState {
                file,
                day: day_index(now_ms()),
            }),
        })
    }

    /// `YYYYMMDD-HHMMSS` stamp for roll names (UTC, sort order = time order).
    fn roll_stamp(now: i64) -> String {
        let (year, month, day) = civil_from_days(day_index(now));
        let secs = seconds_of_day(now);
        let (hour, minute, second) = (secs / 3600, (secs / 60) % 60, secs % 60);
        format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
    }

    /// Active file size right now (one stat per event — the rotation check).
    fn active_size(&self) -> u64 {
        fs::metadata(self.dir.join(ACTIVE_LOG_NAME)).map_or(0, |meta| meta.len())
    }

    /// Rolls the active file when the size threshold is exceeded or the
    /// UTC day changed (size+age rotation, M15 T1).
    fn rotate_if_due(&self, state: &mut RotateState, now: i64) {
        if (self.active_size() >= self.rotation_size_bytes || day_index(now) != state.day)
            && let Err(error) = self.rotate(state, now)
        {
            eprintln!("braid log rotation failed: {error:#}");
        }
    }

    fn rotate(&self, state: &mut RotateState, now: i64) -> Result<()> {
        let stamp = Self::roll_stamp(now);
        let mut candidate = self.dir.join(format!("{ACTIVE_LOG_NAME}.{stamp}"));
        // Two rotations within the same second append a disambiguating seq.
        let mut seq: u32 = 0;
        while candidate.exists() {
            seq += 1;
            candidate = self.dir.join(format!("{ACTIVE_LOG_NAME}.{stamp}-{seq}"));
        }
        fs::rename(self.dir.join(ACTIVE_LOG_NAME), &candidate)
            .with_context(|| format!("rolling {ACTIVE_LOG_NAME} to {}", candidate.display()))?;
        state.file = open_active_file(&self.dir)?;
        state.day = day_index(now);
        enforce_total_budget(
            &self.dir,
            budget_with_headroom(self.max_total_bytes, self.rotation_size_bytes),
        )?;
        Ok(())
    }
}

/// The per-event writer handed to `tracing`: a duplicated file descriptor of
/// the currently active log file (append semantics, shared offset). A failed
/// duplication degrades to a sink so one broken event never panics a worker.
pub struct ActiveFileWriter {
    inner: Box<dyn io::Write + Send>,
}

impl io::Write for ActiveFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl io::Write for RotatingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let now = now_ms();
        self.rotate_if_due(&mut state, now);
        let written = state.file.write(buf)?;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        state.file.flush()
    }
}

impl<'a> MakeWriter<'a> for RotatingWriter {
    type Writer = ActiveFileWriter;

    fn make_writer(&'a self) -> Self::Writer {
        // A poisoned lock only means a rotate panicked mid-write before;
        // recovering the guard keeps logging alive.
        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let now = now_ms();
        // Rotation failure must not lose the event: fall back to appending
        // to the (still-open) active file.
        self.rotate_if_due(&mut state, now);
        match state.file.try_clone() {
            Ok(file) => ActiveFileWriter {
                inner: Box::new(file),
            },
            Err(error) => {
                eprintln!("braid log writer duplication failed: {error}");
                ActiveFileWriter {
                    inner: Box::new(io::sink()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ACTIVE_LOG_NAME, RotatingWriter, enforce_total_budget, ensure_private_dir};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tracing_subscriber::fmt::writer::MakeWriter;

    fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let dir =
            std::env::temp_dir().join(format!("braid-writer-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    #[test]
    fn budget_prunes_oldest_rolls_never_the_active_file() -> anyhow::Result<()> {
        let dir = temp_dir("budget")?;
        ensure_private_dir(&dir)?;
        for (name, mtime_secs) in [
            ("braidd.log.0001", 100_u64),
            ("braidd.log.0002", 200),
            ("braidd.log.0003", 300),
        ] {
            fs::write(dir.join(name), vec![b'x'; 1_000])?;
            let file = fs::File::options().write(true).open(dir.join(name))?;
            file.set_times(
                std::fs::FileTimes::new()
                    .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(mtime_secs)),
            )?;
        }
        fs::write(dir.join(ACTIVE_LOG_NAME), vec![b'a'; 500])?;
        enforce_total_budget(&dir, 1_500)?;
        assert!(
            !dir.join("braidd.log.0001").exists(),
            "oldest roll pruned first"
        );
        assert!(
            !dir.join("braidd.log.0002").exists(),
            "second-oldest pruned to reach the cap"
        );
        assert!(dir.join("braidd.log.0003").exists(), "newest roll kept");
        assert!(
            dir.join(ACTIVE_LOG_NAME).exists(),
            "active file never pruned"
        );
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn size_rotation_produces_stamp_named_rolls() -> anyhow::Result<()> {
        let dir = temp_dir("size")?;
        let writer = RotatingWriter::new(&dir, 64, 10 * 1024 * 1024)?;
        for index in 0..40 {
            let mut writer = writer.make_writer();
            std::io::Write::write_all(
                &mut writer,
                format!("event {index} {}\n", "y".repeat(20)).as_bytes(),
            )?;
        }
        let artifacts = fs::read_dir(&dir)?.filter_map(Result::ok).count();
        assert!(artifacts >= 4, "size rotation produced rolls: {artifacts}");
        let active_len = fs::metadata(dir.join(ACTIVE_LOG_NAME))?.len();
        assert!(
            active_len < 128,
            "active file stays under the threshold: {active_len}"
        );
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
