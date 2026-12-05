//! The `braid db {check,vacuum,export,reset}` CLI surface (M12 T4,
//! `docs/milestones/M12.md`): operator maintenance for the embedded SQLite
//! store. `reset` requires an explicit `--yes` because it deletes durable
//! state (INV-12: destructive operations are confirmable).

use crate::sqlite::SqliteStore;
use crate::sqlite_admin::reset_database;
use anyhow::{Context, Result};
use braid_model::default_run_dir;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// The default database path: `braid.db` inside the private run directory.
#[must_use]
pub fn default_db_path() -> PathBuf {
    default_run_dir().join("braid.db")
}

/// Runs one `braid db …` command against the default database path.
///
/// # Errors
///
/// Returns an error for unknown commands and for any storage failure.
pub fn run_db_command(args: &[String]) -> Result<()> {
    let command = args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    run_db_command_for_path(&command, &default_db_path())
}

/// Runs one `braid db …` command against an explicit path (CLI entry and
/// tests).
///
/// # Errors
///
/// Returns an error for unknown commands, a missing `--yes` on `reset`, or
/// any storage failure.
pub fn run_db_command_for_path(command: &str, path: &Path) -> Result<()> {
    let parts: Vec<&str> = command.split_whitespace().collect();
    match parts.first().copied() {
        Some("check") => {
            let (store, notice) = SqliteStore::open(path)?;
            let report = store.check()?;
            println!(
                "recovery: {}",
                match notice {
                    crate::RecoveryNotice::Clean => "none needed".to_string(),
                    crate::RecoveryNotice::CorruptQuarantined { backup } => {
                        format!(
                            "corrupt database quarantined to {} (doctor warning)",
                            backup.display()
                        )
                    }
                }
            );
            println!(
                "integrity: {} · schema: v{} · journal: {} · path: {}",
                report.integrity,
                report.user_version,
                report.journal_mode,
                path.display()
            );
            Ok(())
        }
        Some("vacuum") => {
            let (store, _) = SqliteStore::open(path)?;
            store.vacuum()?;
            println!("vacuumed {}", path.display());
            Ok(())
        }
        Some("export") => {
            print!("{}", export_to_string(path)?);
            std::io::stdout()
                .flush()
                .context("flushing export output")?;
            Ok(())
        }
        Some("reset") => {
            if !parts.contains(&"--yes") {
                return Err(anyhow::Error::new(
                    braid_proto::error_codes::CodedError::new(
                        braid_proto::error_codes::ErrorCode::StateConflict,
                        "braid db reset deletes durable state; pass --yes to confirm",
                    ),
                ));
            }
            reset_database(path)?;
            println!("reset {}", path.display());
            Ok(())
        }
        // M29 T3: §9-corrected codes — unknown/missing subcommands are
        // validation errors (`E3002` unknown method), not state conflicts.
        Some(other) => Err(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::UnknownMethod,
                format!(
                    "unknown braid db command '{other}' (supported: check, vacuum, export, reset --yes)"
                ),
            ),
        )),
        None => Err(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::UnknownMethod,
                "braid db needs a command (check, vacuum, export, reset --yes)",
            ),
        )),
    }
}

/// Exports every durable table as one JSON document (`braid db export`).
///
/// # Errors
///
/// Returns an error when the store cannot be opened or serialized.
pub fn export_to_string(path: &Path) -> Result<String> {
    let (store, notice) = SqliteStore::open(path)?;
    let recovery = match notice {
        crate::RecoveryNotice::Clean => "clean",
        crate::RecoveryNotice::CorruptQuarantined { .. } => "quarantined",
    };
    let document = serde_json::json!({
        "recovery": recovery,
        "tables": store.export_tables()?,
    });
    serde_json::to_string_pretty(&document).context("serializing export")
}
