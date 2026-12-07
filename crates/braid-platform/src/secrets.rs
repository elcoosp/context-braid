//! The secret-store seam (M74 T1, `docs/milestones/M74.md`): one tiny
//! capability trait for per-service credential items, the deterministic
//! in-memory store for tests and non-macOS hosts, and — on macOS — the
//! `SecItem*` Keychain wrapper in [`crate::macos::keychain`].
//!
//! Plan contract: **T1** "Keychain wrapper (`SecItem*`) with access control,
//! per-service items, zeroize in memory; migrate `drop.json` tokens." The
//! vault layer that consumes this seam lives in `braid_git::vault`.

use std::sync::{Arc, Mutex};

/// Per-service secret storage (M74 T1). Items are keyed by
/// `(service, account)` pairs so the forge vault and the Drop Inbox can
/// never read each other's entries.
pub trait SecretStore: Send + Sync {
    /// The raw bytes stored for `(service, account)`, or `None` when the
    /// item does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error when the platform store cannot be queried (Keychain
    /// unavailable, access denied).
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String>;

    /// Creates or overwrites the item for `(service, account)`.
    ///
    /// # Errors
    /// Returns an error when the platform store refuses the write.
    fn set(&self, service: &str, account: &str, value: &[u8]) -> Result<(), String>;

    /// Removes the item for `(service, account)`; removing a missing item
    /// is not an error (idempotent, INV-14).
    ///
    /// # Errors
    /// Returns an error when the platform store refuses the delete.
    fn delete(&self, service: &str, account: &str) -> Result<(), String>;

    /// Whether items survive process restarts: the Keychain is persistent;
    /// the in-memory store is session-only and callers must keep their
    /// honest degraded mode (INV-15) instead of pretending.
    fn persistent(&self) -> bool;
}

/// In-memory [`SecretStore`]: the deterministic fake for tests and the
/// session-only store off-macOS. Values are kept verbatim — the zeroization
/// contract belongs to the vault layer's typed handles.
#[derive(Default)]
pub struct MemorySecretStore {
    items: Mutex<std::collections::HashMap<(String, String), Vec<u8>>>,
    persistent: std::sync::atomic::AtomicBool,
}

impl MemorySecretStore {
    /// Scripts whether this store should report itself persistent (tests
    /// exercise both doctor verdicts with the same fake).
    pub fn set_persistent(&self, persistent: bool) {
        self.persistent
            .store(persistent, std::sync::atomic::Ordering::SeqCst);
    }

    /// The number of stored items (test/diagnostic helper).
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.lock().map_or(0, |guard| guard.len())
    }

    /// Whether the store holds no items.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        let key = (service.to_string(), account.to_string());
        Ok(self
            .items
            .lock()
            .ok()
            .and_then(|guard| guard.get(&key).cloned()))
    }

    fn set(&self, service: &str, account: &str, value: &[u8]) -> Result<(), String> {
        let key = (service.to_string(), account.to_string());
        match self.items.lock() {
            Ok(mut guard) => {
                guard.insert(key, value.to_vec());
                Ok(())
            }
            Err(_) => Err("secret store lock poisoned".to_string()),
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), String> {
        let key = (service.to_string(), account.to_string());
        if let Ok(mut guard) = self.items.lock() {
            guard.remove(&key);
        }
        Ok(())
    }

    fn persistent(&self) -> bool {
        self.persistent.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The secret store for the running OS: the `SecItem*` Keychain wrapper on
/// macOS; the session-only in-memory store elsewhere (M74 T1; off-macOS
/// hosts keep plaintext migration disabled — see the doctor's
/// `forge.credentials` check).
#[must_use]
pub fn default_secret_store() -> Arc<dyn SecretStore> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(crate::macos::keychain::KeychainStore::default())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(MemorySecretStore::default())
    }
}
