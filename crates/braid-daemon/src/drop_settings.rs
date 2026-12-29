//! The Drop transport settings migration (M136 T1, `docs/milestones/M136.md`):
//! every credential the transports need resolves vault-first — the M74
//! GitHub token and, since M136, the S3 `secret_access_key` (per-bucket
//! items). The pre-M136 doctor flagged the plaintext S3 key ("the keys
//! ride `drop.json` in plaintext until the M136 credential hardening");
//! the migration moves it and hands back the scrubbed document. Split
//! from `drop_inbox.rs` for the M1 A3 source-file budget; the audited
//! `braid_daemon::drop_inbox::…` import paths are preserved there.

use crate::drop_inbox::{drop_config_path, migrate_drop_token};
use crate::drop_transport::{DropSettings, parse_drop_settings};
use braid_platform::secrets::SecretStore;
use std::fs;

/// The secret-store account of one S3 transport's secret key (M136: the
/// per-bucket item the migrated `secret_access_key` lives in).
#[must_use]
pub fn s3_secret_account(bucket: &str) -> String {
    format!("s3/{}", bucket.trim())
}

/// The secret-store account of one relay transport's read key (M138:
/// the per-endpoint item the migrated `read_key` lives in).
#[must_use]
pub fn relay_read_key_account(endpoint: &str) -> String {
    format!("relay/{}", endpoint.trim())
}

/// The M136 transport-settings migration outcome (`docs/milestones/M136.md`):
/// the pre-M136 doctor flagged the S3 transport with "the keys ride
/// `drop.json` in plaintext until the M136 credential hardening" — this
/// pass moves the `secret_access_key` into the per-bucket secret-store
/// item and hands back the scrubbed document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsMigrationOutcome {
    /// The parsed settings (carrying the secret the session needs).
    pub settings: Option<DropSettings>,
    /// Whether the S3 key moved into the store during this pass.
    pub migrated: bool,
    /// The document without the plaintext key — rewriting the file is the
    /// caller's job (the real loader passes the path), mirroring M74.
    pub scrubbed: Option<String>,
}

/// M136 T1 ("token only ever in Keychain") for the S3 transport: parses
/// `drop.json` and, on a persistent store, moves the plaintext
/// `secret_access_key` into the secret store (per-bucket item) and returns
/// the scrubbed document. On a session-only store the honest degraded mode
/// keeps the file untouched (INV-15) — the doctor surfaces the warning
/// instead of pretending. The GitHub legacy token migration
/// ([`migrate_drop_token`]) is unchanged underneath.
#[must_use]
pub fn migrate_drop_settings(raw: &str, store: &dyn SecretStore) -> SettingsMigrationOutcome {
    let none = |settings| SettingsMigrationOutcome {
        settings,
        migrated: false,
        scrubbed: None,
    };
    let doc: serde_json::Value = match serde_json::from_str(raw) {
        Ok(value) => value,
        Err(_) => return none(parse_drop_settings(raw)),
    };
    let transport = doc
        .get("transport")
        .and_then(serde_json::Value::as_str)
        .map_or("", str::trim);
    // M138 (`docs/milestones/M138.md`): the relay's read key migrates
    // vault-first exactly like the S3 key (the M136 T1 posture — the
    // credential never rides `drop.json` once a persistent store exists).
    if transport == "relay" {
        let endpoint = doc
            .get("endpoint")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let read_key = doc
            .get("read_key")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let (Some(endpoint), Some(read_key)) = (endpoint, read_key) else {
            return none(parse_drop_settings(raw));
        };
        if !store.persistent() {
            return none(parse_drop_settings(raw));
        }
        if store
            .set(
                braid_git::vault::DROP_SERVICE,
                &relay_read_key_account(endpoint),
                read_key.as_bytes(),
            )
            .is_err()
        {
            return none(parse_drop_settings(raw));
        }
        let mut scrubbed_doc = doc;
        if let Some(object) = scrubbed_doc.as_object_mut() {
            object.remove("read_key");
        }
        return SettingsMigrationOutcome {
            settings: parse_drop_settings(raw),
            migrated: true,
            scrubbed: serde_json::to_string(&scrubbed_doc).ok(),
        };
    }
    let secret = doc
        .get("secret_access_key")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let bucket = doc
        .get("bucket")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let (Some(secret), Some(bucket)) = (secret, bucket) else {
        return none(parse_drop_settings(raw));
    };
    if transport != "s3" || !store.persistent() {
        return none(parse_drop_settings(raw));
    }
    let stored = store
        .set(
            braid_git::vault::DROP_SERVICE,
            &s3_secret_account(bucket),
            secret.as_bytes(),
        )
        .is_ok();
    if !stored {
        return none(parse_drop_settings(raw));
    }
    let mut scrubbed_doc = doc;
    if let Some(object) = scrubbed_doc.as_object_mut() {
        object.remove("secret_access_key");
    }
    SettingsMigrationOutcome {
        settings: parse_drop_settings(raw),
        migrated: true,
        scrubbed: serde_json::to_string(&scrubbed_doc).ok(),
    }
}

/// M135 T4 — loads the transport settings and resolves the transport's
/// credential exactly the way M74 taught (vault first, then a legacy
/// plaintext migration). M136 extends the vaulted material to the S3
/// transport: `secret_access_key` resolves from the per-bucket store item
/// (the plaintext file migrates on load). Any missing or unparseable
/// document reads as *unconfigured* — the caller schedules zero polls
/// (A2). Public since M136: the CLI relay (`braid drop upload`) resolves
/// the same settings the ingestor runs.
#[must_use]
pub fn load_settings_with_store(store: &dyn SecretStore) -> Option<(DropSettings, Option<String>)> {
    let path = drop_config_path()?;
    crate::drop_inbox::harden_drop_config_permissions(&path);
    let raw = fs::read_to_string(path).ok()?;
    resolve_settings(&raw, store)
}

/// The pure core of [`load_settings_with_store`] (M136): the ingestor, the
/// CLI relay and the tests share the exact credential resolution.
#[must_use]
pub fn resolve_settings(
    raw: &str,
    store: &dyn SecretStore,
) -> Option<(DropSettings, Option<String>)> {
    let mut settings = migrate_drop_settings(raw, store).settings?;
    let token = if settings.needs_github_credential() {
        // Fail closed, the audited posture: a GitHub drop without a
        // resolvable credential is unconfigured, not guessed (INV-15).
        Some(resolve_github_token(raw, store)?)
    } else if let DropSettings::S3 {
        bucket,
        secret_access_key,
        ..
    } = &mut settings
    {
        if let Some(bytes) = store
            .get(braid_git::vault::DROP_SERVICE, &s3_secret_account(bucket))
            .ok()
            .flatten()
            && let Ok(from_vault) = String::from_utf8(bytes)
            && !from_vault.trim().is_empty()
        {
            *secret_access_key = from_vault;
        }
        None
    } else if let DropSettings::Relay {
        endpoint, read_key, ..
    } = &mut settings
    {
        // M138: the relay read key resolves vault-first too — the
        // plaintext document migrates on load, the store item wins.
        if let Some(bytes) = store
            .get(
                braid_git::vault::DROP_SERVICE,
                &relay_read_key_account(endpoint),
            )
            .ok()
            .flatten()
            && let Ok(from_vault) = String::from_utf8(bytes)
            && !from_vault.trim().is_empty()
        {
            *read_key = from_vault;
        }
        None
    } else {
        None
    };
    Some((settings, token))
}

/// Vault-first credential resolution (M135 T4): the secret store carries
/// the migrated token; a legacy plaintext document migrates on this pass
/// (the M74 write-and-scrub) and yields the token for the session.
fn resolve_github_token(raw: &str, store: &dyn SecretStore) -> Option<String> {
    if let Some(bytes) = store
        .get(
            braid_git::vault::DROP_SERVICE,
            braid_git::vault::GITHUB_ACCOUNT,
        )
        .ok()
        .flatten()
    {
        let token = String::from_utf8_lossy(&bytes).into_owned();
        if !token.trim().is_empty() {
            return Some(token);
        }
    }
    migrate_drop_token(raw, store)
        .config
        .map(|config| config.token)
        .filter(|token| !token.trim().is_empty())
}
