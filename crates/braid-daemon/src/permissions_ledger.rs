//! The permission-grant ledger (M97 T2, `docs/milestones/M97.md`:
//! "Detect 'granted but stale after update' and guide re-grant"): the
//! persisted record of when each permission was last *observed granted*
//! by a probe, kept beside the M22 update state in the private run
//! directory so a grant confirmed before an update can be distinguished
//! from one confirmed after it.
//!
//! Why a ledger at all: TCC grants are keyed to the code signature, and
//! an update re-signs the binary (the M0 ad-hoc-signature finding) — a
//! grant observed before the update may silently not apply afterwards.
//! The staleness rule is positive evidence only (INV-15): a permission is
//! stale exactly when a probe observed it granted *before* the latest
//! applied update; the first post-update observation re-confirms the
//! grant and clears the flag. The file is one small JSON map, rewritten
//! atomically (tmp + rename, the INV-06 write discipline); it is
//! observational state — never user data, never a permission *store*.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `<run dir>/permissions-ledger.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PermissionsLedger {
    /// Permission kind id (`accessibility`, `screen_recording`) → epoch
    /// millis of the last probe run that observed it granted.
    pub last_confirmed_granted_ms: BTreeMap<String, u64>,
}

/// The ledger file's path in the private run directory.
#[must_use]
pub fn ledger_path(run_dir: &Path) -> PathBuf {
    run_dir.join("permissions-ledger.json")
}

/// Reads the ledger (`None` before the first describe ever confirmed a
/// grant).
///
/// # Errors
///
/// Returns an error when the file exists but is unreadable (a corrupted
/// ledger is surfaced, never silently reset — the staleness flag would
/// otherwise flip without evidence).
pub fn read_ledger(run_dir: &Path) -> Result<Option<PermissionsLedger>, std::io::Error> {
    let path = ledger_path(run_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|err| std::io::Error::other(err.to_string()))
}

/// Records that `granted_kinds` were observed granted at `now_ms` —
/// creating the run directory if needed and writing atomically. Only the
/// granted kinds are stamped; denied/unknown kinds keep their last
/// confirmation (a revoked grant does not erase the history the staleness
/// rule reasons over).
///
/// # Errors
///
/// Returns an error when the run directory cannot be created or the file
/// cannot be written.
pub fn record_grants(
    run_dir: &Path,
    granted_kinds: &[String],
    now_ms: u64,
) -> Result<(), std::io::Error> {
    let mut ledger = read_ledger(run_dir)?.unwrap_or_default();
    for kind in granted_kinds {
        ledger
            .last_confirmed_granted_ms
            .insert(kind.clone(), now_ms);
    }
    write_ledger(run_dir, &ledger)
}

/// Atomic ledger write: tmp file + rename, so a crash mid-write never
/// leaves a half JSON (the INV-06 `.part` discipline, applied to the run
/// dir).
fn write_ledger(run_dir: &Path, ledger: &PermissionsLedger) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(run_dir)?;
    let json = serde_json::to_string_pretty(ledger)
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    let tmp = ledger_path(run_dir).with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, ledger_path(run_dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_records_and_reads_back() -> anyhow::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("braid-m97-ledger-")
            .tempdir()?;
        let run_dir = dir.path();
        assert!(read_ledger(run_dir)?.is_none(), "no ledger before a grant");
        record_grants(run_dir, &["accessibility".to_string()], 1_000)?;
        let ledger = read_ledger(run_dir)?.expect("ledger after the grant");
        assert_eq!(
            ledger.last_confirmed_granted_ms.get("accessibility"),
            Some(&1_000)
        );
        // A later confirmation stamps over the earlier one.
        record_grants(run_dir, &["accessibility".to_string()], 2_000)?;
        let ledger = read_ledger(run_dir)?.expect("ledger after the update");
        assert_eq!(
            ledger.last_confirmed_granted_ms.get("accessibility"),
            Some(&2_000)
        );
        Ok(())
    }

    #[test]
    fn ledger_write_is_atomic_and_rejects_corruption() -> anyhow::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("braid-m97-ledger-bad-")
            .tempdir()?;
        let run_dir = dir.path();
        record_grants(run_dir, &["screen_recording".to_string()], 500)?;
        assert!(
            !ledger_path(run_dir).with_extension("json.tmp").exists(),
            "the tmp file never survives the rename"
        );
        std::fs::write(ledger_path(run_dir), "not json")?;
        assert!(
            read_ledger(run_dir).is_err(),
            "a corrupted ledger is an error, never a silent reset"
        );
        Ok(())
    }
}
