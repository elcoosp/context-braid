//! The M135 Drop Inbox transport health check (T3): the configured
//! transport kind and its readiness — credential in the M74 vault, folder
//! present, S3 keys honestly flagged until M136. Split from
//! `checks.rs` (source-file budget).

use super::checks::result;
use super::{CheckResult, CheckStatus, DoctorContext};
use std::fs;

/// M135 T3 (`docs/milestones/M135.md`) — the per-transport Drop Inbox
/// health check: the configured transport kind and its readiness
/// (credential resolvable, folder present). Unconfigured is an honest
/// `Skipped` (INV-15) — zero polls and zero API calls is the configured
/// absence, not a failure.
pub(super) fn drop_transports(context: &DoctorContext) -> CheckResult {
    let Some(path) = &context.drop_config_path else {
        return result(
            "drop.transports",
            CheckStatus::Skipped,
            "no data dir — the Drop Inbox cannot be configured on this platform",
        );
    };
    let raw = fs::read_to_string(path).unwrap_or_default();
    if raw.trim().is_empty() {
        return result(
            "drop.transports",
            CheckStatus::Skipped,
            "no drop.json — the Drop Inbox is unconfigured (M135 A2: zero polls)",
        );
    }
    let Some(settings) = crate::drop_transport::parse_drop_settings(&raw) else {
        return result(
            "drop.transports",
            CheckStatus::Warn,
            "drop.json is present but does not parse as a transport document — check the transport key (M135 T4)",
        );
    };
    let github_credential = || {
        context
            .secret_store
            .as_ref()
            .and_then(|store| {
                store
                    .get(
                        braid_git::vault::DROP_SERVICE,
                        braid_git::vault::GITHUB_ACCOUNT,
                    )
                    .ok()
                    .flatten()
            })
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .filter(|token| !token.trim().is_empty())
    };
    match &settings {
        crate::drop_transport::DropSettings::GitHubRelease { repo, release_id } => {
            let detail = format!("transport github_release for {repo} (release {release_id})");
            match github_credential() {
                Some(_) => result(
                    "drop.transports",
                    CheckStatus::Pass,
                    format!("{detail} — credential in the secret store"),
                ),
                None => result(
                    "drop.transports",
                    CheckStatus::Warn,
                    "transport configured but no resolvable GitHub credential in the secret store — the inbox will not poll (M74)",
                ),
            }
        }
        crate::drop_transport::DropSettings::GitHubRepo { repo, branch, dir } => {
            let detail = format!("transport github_repo for {repo} ({branch}/{dir})");
            match github_credential() {
                Some(_) => result(
                    "drop.transports",
                    CheckStatus::Pass,
                    format!("{detail} — credential in the secret store"),
                ),
                None => result(
                    "drop.transports",
                    CheckStatus::Warn,
                    "transport configured but no resolvable GitHub credential in the secret store — the inbox will not poll (M74)",
                ),
            }
        }
        crate::drop_transport::DropSettings::Folder { root, .. } => {
            if root.is_dir() {
                result(
                    "drop.transports",
                    CheckStatus::Pass,
                    format!("transport folder at {}", root.display()),
                )
            } else {
                result(
                    "drop.transports",
                    CheckStatus::Warn,
                    format!(
                        "transport folder at {} — the folder is missing (create it or fix drop.json)",
                        root.display()
                    ),
                )
            }
        }
        crate::drop_transport::DropSettings::S3 { bucket, prefix, .. } => result(
            "drop.transports",
            CheckStatus::Warn,
            format!(
                "transport s3 (bucket {bucket}, prefix {prefix}) — the keys ride drop.json in plaintext until the M136 credential hardening; keep the file 0600"
            ),
        ),
    }
}
