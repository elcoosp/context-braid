//! M74 (`docs/milestones/M74.md`) — the `drop.json` token migration, pinned
//! by the plan's acceptance criterion:
//!
//! > **M74 A1.** "No credential is stored in plaintext config after
//! > migration; `doctor` verifies."
//!
//! The migration moves the legacy plaintext Drop Inbox token into the
//! per-service secret store and rewrites the file without it; on a
//! session-only store the honest degraded mode keeps the file untouched
//! (INV-15) and the doctor's `forge.credentials` check surfaces the warning.

use braid_daemon::drop_inbox::migrate_drop_token;
use braid_platform::secrets::{MemorySecretStore, SecretStore};

const LEGACY_DOC: &str =
    r#"{"repo":"elcoosp/agent-drops","release_id":42,"token":"ghp_legacy1234567890"}"#;

#[test]
fn m74_a1_plaintext_token_migrates_and_file_is_scrubbed() {
    let store = MemorySecretStore::default();
    store.set_persistent(true); // Keychain-like: migration is safe.

    let outcome = migrate_drop_token(LEGACY_DOC, &store);
    assert!(
        outcome.migrated,
        "the token must move on a persistent store"
    );
    let config = outcome.config.unwrap_or_else(|| std::process::exit(1));
    assert_eq!(config.repo, "elcoosp/agent-drops");
    assert_eq!(config.release_id, 42);
    assert_eq!(config.token, "ghp_legacy1234567890");

    // The store now holds the token under the Drop Inbox service item.
    let stored = store
        .get(
            braid_git::vault::DROP_SERVICE,
            braid_git::vault::GITHUB_ACCOUNT,
        )
        .unwrap_or_else(|_err| std::process::exit(1));
    assert_eq!(
        stored.as_deref(),
        Some("ghp_legacy1234567890".as_bytes()),
        "token lives in the per-service item"
    );

    // Rewriting the file is the caller's job (the real loader passes the
    // path); the scrubbed document must carry no token field at all.
    let scrubbed = serde_json::to_string(&braid_daemon::drop_inbox::DropConfigFile {
        repo: config.repo,
        release_id: config.release_id,
        token: None,
        // M135 T4: the transport key rides the scrubbed document untouched.
        transport: None,
    })
    .unwrap_or_else(|_err| std::process::exit(1));
    assert!(!scrubbed.contains("token"), "scrubbed doc: {scrubbed}");
    assert!(scrubbed.contains("agent-drops"));
}

#[test]
fn m74_a1_session_only_store_keeps_plaintext_honestly() {
    // INV-15: without a persistent store, migrating would LOSE the token on
    // restart — the honest degraded mode keeps the file and reports no
    // migration; the doctor surfaces the warning instead of pretending.
    let store = MemorySecretStore::default();
    let outcome = migrate_drop_token(LEGACY_DOC, &store);
    assert!(!outcome.migrated);
    let config = outcome.config.unwrap_or_else(|| std::process::exit(1));
    assert_eq!(config.token, "ghp_legacy1234567890");
    assert!(
        store
            .get(
                braid_git::vault::DROP_SERVICE,
                braid_git::vault::GITHUB_ACCOUNT,
            )
            .unwrap_or_else(|_err| std::process::exit(1))
            .is_none(),
        "nothing stored on a session-only store"
    );
}

#[test]
fn migration_pulls_the_stored_token_when_file_is_scrubbed() {
    // The steady state after migration: the file has no token, the store
    // does — the loader rehydrates the config from the store.
    let store = MemorySecretStore::default();
    store.set_persistent(true);
    store
        .set(
            braid_git::vault::DROP_SERVICE,
            braid_git::vault::GITHUB_ACCOUNT,
            b"ghp_in_store1234567890",
        )
        .unwrap_or_else(|_err| std::process::exit(1));

    let scrubbed = r#"{"repo":"elcoosp/agent-drops","release_id":42}"#;
    let outcome = migrate_drop_token(scrubbed, &store);
    assert!(!outcome.migrated, "nothing to migrate");
    let config = outcome.config.unwrap_or_else(|| std::process::exit(1));
    assert_eq!(config.token, "ghp_in_store1234567890");
}

#[test]
fn malformed_or_incomplete_documents_load_as_none() {
    let store = MemorySecretStore::default();
    for raw in ["", "not json", r#"{"repo":"","release_id":0}"#] {
        let outcome = migrate_drop_token(raw, &store);
        assert!(outcome.config.is_none(), "raw={raw:?}");
        assert!(!outcome.migrated);
    }
}
