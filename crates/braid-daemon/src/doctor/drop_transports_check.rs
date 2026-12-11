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
        crate::drop_transport::DropSettings::S3 { bucket, prefix, .. } => {
            let vaulted = context.secret_store.as_ref().is_some_and(|store| {
                store
                    .get(
                        braid_git::vault::DROP_SERVICE,
                        &crate::drop_inbox::s3_secret_account(bucket),
                    )
                    .ok()
                    .flatten()
                    .is_some_and(|bytes| !bytes.is_empty())
            });
            let plaintext = raw.contains("secret_access_key");
            let detail = format!("transport s3 (bucket {bucket}, prefix {prefix})");
            match (vaulted, plaintext) {
                // M136: the key lives in the secret store and the file no
                // longer carries it — the audited posture.
                (true, false) => result(
                    "drop.transports",
                    CheckStatus::Pass,
                    format!("{detail} — S3 secret key in the secret store (M136)"),
                ),
                (true, true) => result(
                    "drop.transports",
                    CheckStatus::Warn,
                    format!(
                        "{detail} — the secret key is vaulted but drop.json still carries it in plaintext; rewrite the file from the migrated document (M136)"
                    ),
                ),
                (false, true) => result(
                    "drop.transports",
                    CheckStatus::Warn,
                    format!(
                        "{detail} — the S3 secret key rides drop.json in plaintext (session-only store: the honest degraded mode, INV-15); keep the file 0600"
                    ),
                ),
                (false, false) => result(
                    "drop.transports",
                    CheckStatus::Warn,
                    format!(
                        "{detail} — no resolvable S3 secret key in the secret store — the transport will not poll (M136)"
                    ),
                ),
            }
        }
        crate::drop_transport::DropSettings::Relay { endpoint, .. } => {
            // M138 (`docs/milestones/M138.md`): the relay read key
            // follows the M136 posture — vault-first, plaintext warned.
            let vaulted = context.secret_store.as_ref().is_some_and(|store| {
                store
                    .get(
                        braid_git::vault::DROP_SERVICE,
                        &crate::drop_inbox::relay_read_key_account(endpoint),
                    )
                    .ok()
                    .flatten()
                    .is_some_and(|bytes| !bytes.is_empty())
            });
            let plaintext = raw.contains("read_key");
            let detail = format!("transport relay at {endpoint}");
            match (vaulted, plaintext) {
                (true, false) => result(
                    "drop.transports",
                    CheckStatus::Pass,
                    format!("{detail} — read key in the secret store (M138)"),
                ),
                (true, true) => result(
                    "drop.transports",
                    CheckStatus::Warn,
                    format!(
                        "{detail} — the read key is vaulted but drop.json still carries it in plaintext; rewrite the file from the migrated document (M138)"
                    ),
                ),
                (false, true) => result(
                    "drop.transports",
                    CheckStatus::Warn,
                    format!(
                        "{detail} — the relay read key rides drop.json in plaintext (session-only store: the honest degraded mode, INV-15); keep the file 0600"
                    ),
                ),
                (false, false) => result(
                    "drop.transports",
                    CheckStatus::Warn,
                    format!(
                        "{detail} — no resolvable relay read key in the secret store — the transport will not poll (M138)"
                    ),
                ),
            }
        }
    }
}

/// M136 T3 (`docs/milestones/M136.md`) — the Drop upload-session audit:
/// the outstanding per-session tokens (A1's scoped credentials), the
/// revocation state the UI acts on (A2) and the long-lived credential's
/// rotation reminder (T3). Without a session registry the check is an
/// honest `Skipped` (INV-15).
pub(super) fn drop_sessions(context: &DoctorContext) -> CheckResult {
    let Some(store) = context.secret_store.clone() else {
        return result(
            "drop.sessions",
            CheckStatus::Skipped,
            "no secret store — session upload tokens cannot persist (M136)",
        );
    };
    let registry = crate::drop_auth::DropSessionRegistry::new(store.clone());
    let now_ms = u64::try_from(context.now_ms.max(0)).unwrap_or(0);
    let sessions = match registry.outstanding(now_ms) {
        Ok(sessions) => sessions,
        Err(err) => {
            return result(
                "drop.sessions",
                CheckStatus::Warn,
                format!("the drop session registry could not be read: {err}"),
            );
        }
    };
    if sessions.is_empty() {
        return result(
            "drop.sessions",
            CheckStatus::Pass,
            "no outstanding drop upload sessions (M136)",
        );
    }
    let oldest_expiry = sessions
        .iter()
        .map(|record| record.expires_at_ms)
        .min()
        .unwrap_or_default();
    let expires_in = oldest_expiry.saturating_sub(now_ms);
    result(
        "drop.sessions",
        CheckStatus::Pass,
        format!(
            "{} outstanding drop upload session(s) — oldest expires in {expires_in} ms; revoke with `braid drop revoke` (M136 A2)",
            sessions.len()
        ),
    )
}

/// M136 T3 — the rotation reminder for the long-lived Drop credential:
/// compares the migration-recorded issuance timestamp against the
/// 7-day window. Unknown provenance is the honest degraded verdict
/// (rotate to record it), not a silent pass.
pub(super) fn drop_rotation(context: &DoctorContext) -> CheckResult {
    let Some(store) = context.secret_store.as_ref() else {
        return result(
            "drop.rotation",
            CheckStatus::Skipped,
            "no secret store — the rotation reminder cannot consult provenance (M136)",
        );
    };
    let issued_at = match crate::drop_auth::credential_issued_at_ms(store.as_ref()) {
        Ok(issued_at) => issued_at,
        Err(err) => {
            return result(
                "drop.rotation",
                CheckStatus::Warn,
                format!("the drop credential provenance could not be read: {err}"),
            );
        }
    };
    let Some(issued_at_ms) = issued_at else {
        return result(
            "drop.rotation",
            CheckStatus::Warn,
            "the Drop credential's age is unknown (no provenance record) — rotate it to record provenance (M136 T3)",
        );
    };
    let now_ms = u64::try_from(context.now_ms.max(0)).unwrap_or(0);
    if crate::drop_auth::rotation_due(issued_at_ms, now_ms) {
        result(
            "drop.rotation",
            CheckStatus::Warn,
            "the Drop credential is older than the 7-day rotation window — rotate it (M136 T3)",
        )
    } else {
        result(
            "drop.rotation",
            CheckStatus::Pass,
            format!(
                "the Drop credential's provenance is fresh ({issued_at_ms}, within the 7-day window)"
            ),
        )
    }
}
