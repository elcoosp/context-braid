//! M20 T1/T4 — the installer's path layout (`InstallLayout`).
//!
//! Every path the installer writes or removes derives from four roots —
//! the home directory, the application-support root, the caches root and
//! the logs root — so `braid install` / `braid uninstall` are testable on
//! any host: `detect()` resolves the real roots through the `dirs` crate
//! while tests inject a temporary `~/Library` mirror via
//! [`InstallLayout::for_roots`] (M20 A1–A3 fault-injection, idempotency and
//! purge tests run against a fake layout).

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The stable path set of a `ContextBraid` installation.
///
/// All artifacts live under a single base directory inside the
/// application-support root so a plain uninstall can remove the program
/// while `--purge` removes the data (M20 T4):
///
/// ```text
/// <app_support>/ContextBraid/
/// ├── bin/braid              installed CLI (atomic swap, M0 H-063)
/// ├── bin/braid-host         symlink to `braid` (native messaging)
/// ├── ContextBraid.app       the app bundle (atomic exchange swap)
/// ├── ContextBraid.app.prev  the previous bundle, kept for rollback (T1)
/// ├── staging/               where the next bundle is assembled (T1)
/// ├── approved-extensions.json   the extension-approval ledger (T2)
/// └── …daemon data (store, config, drop.json)…
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallLayout {
    /// The user's home directory.
    pub home: PathBuf,
    /// The application-support root (`~/Library/Application Support` on
    /// macOS, `$XDG_DATA_HOME`/`~/.local/share` elsewhere).
    pub app_support: PathBuf,
    /// The caches root (`~/Library/Caches` / `$XDG_CACHE_HOME`).
    pub caches: PathBuf,
    /// The logs root (`~/Library/Logs` / `$XDG_STATE_HOME`).
    pub logs: PathBuf,
}

impl InstallLayout {
    /// Builds a layout from explicit roots (the seam the acceptance tests
    /// use).
    #[must_use]
    pub fn for_roots(home: PathBuf, app_support: PathBuf, caches: PathBuf, logs: PathBuf) -> Self {
        Self {
            home,
            app_support,
            caches,
            logs,
        }
    }

    /// Resolves the real installation roots for the current user.
    ///
    /// # Errors
    ///
    /// Returns an error when the home or application-support directories
    /// cannot be resolved.
    pub fn detect() -> Result<Self> {
        let home = dirs::home_dir().context("could not resolve the home directory")?;
        let app_support =
            dirs::data_local_dir().context("could not resolve the application-support root")?;
        let caches = dirs::cache_dir().unwrap_or_else(|| home.join(".cache"));
        #[cfg(target_os = "macos")]
        let logs = home.join("Library/Logs");
        #[cfg(not(target_os = "macos"))]
        let logs = dirs::state_dir().unwrap_or_else(|| home.join(".local/state"));
        Ok(Self::for_roots(home, app_support, caches, logs))
    }

    /// `<app_support>/ContextBraid` — the base directory holding program
    /// and data.
    #[must_use]
    pub fn base(&self) -> PathBuf {
        self.app_support.join("ContextBraid")
    }

    /// The installed `braid` binary.
    #[must_use]
    pub fn braid_bin(&self) -> PathBuf {
        self.base().join("bin/braid")
    }

    /// The `braid-host` symlink the native-messaging manifests point at.
    #[must_use]
    pub fn host_link(&self) -> PathBuf {
        self.base().join("bin/braid-host")
    }

    /// The app bundle.
    #[must_use]
    pub fn app_bundle(&self) -> PathBuf {
        self.base().join("ContextBraid.app")
    }

    /// The previous bundle kept for rollback (M20 T1).
    #[must_use]
    pub fn previous_bundle(&self) -> PathBuf {
        self.base().join("ContextBraid.app.prev")
    }

    /// The staging directory where the next bundle is assembled on the
    /// same volume as the live one (M20 T1).
    #[must_use]
    pub fn staging_dir(&self) -> PathBuf {
        self.base().join("staging")
    }

    /// The staged bundle inside [`InstallLayout::staging_dir`].
    #[must_use]
    pub fn staged_bundle(&self) -> PathBuf {
        self.staging_dir().join("ContextBraid.app")
    }

    /// The extension-approval ledger (M20 T2).
    #[must_use]
    pub fn ledger_path(&self) -> PathBuf {
        self.base().join("approved-extensions.json")
    }

    /// The launchd agent plist (`~/Library/LaunchAgents/com.contextbraid.daemon.plist`).
    #[must_use]
    pub fn launch_agent_plist(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents/com.contextbraid.daemon.plist")
    }

    /// `<caches>/ContextBraid` — runtime caches (charts, drop inbox).
    #[must_use]
    pub fn cache_dir(&self) -> PathBuf {
        self.caches.join("ContextBraid")
    }

    /// `<logs>/ContextBraid` — the structured logs directory (M15).
    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.logs.join("ContextBraid")
    }

    /// Creates the directories the installer writes into.
    ///
    /// # Errors
    ///
    /// Returns an error when a directory cannot be created.
    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            self.base(),
            self.base().join("bin"),
            self.staging_dir(),
            self.cache_dir(),
            self.logs_dir(),
        ] {
            fs_err_create_dir_all(&dir)?;
        }
        Ok(())
    }
}

// Thin wrapper keeps the call sites readable without importing `std::fs` in
// a module that only needs one operation.
fn fs_err_create_dir_all(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)
        .map_err(|err| anyhow::anyhow!("creating {}: {err}", path.display()))
}
