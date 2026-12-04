//! Local, first-party configuration (`config.toml`) for the daemon and the
//! native-messaging host.
//!
//! M0 hardening (`docs/milestones/M0.md`): the default socket lives in a
//! private 0700 run directory (H-003), loads are parse-error tolerant with a
//! `.bak` backup (H-059) and saves are atomic tmp+rename writes.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReposConfig {
    /// Defaults so a v2 document (`repos.roots[]`, M14) re-parses as v1.
    #[serde(default = "default_root_dir")]
    pub root_dir: String,
    #[serde(default = "default_ignore")]
    pub ignore: Vec<String>,
}

pub(crate) fn default_root_dir() -> String {
    "~/Documents/Repos".to_string()
}

pub(crate) fn default_ignore() -> Vec<String> {
    vec![
        ".git".into(),
        "node_modules".into(),
        "target".into(),
        ".build".into(),
    ]
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default = "default_socket_path")]
    pub socket_path: String,
    /// REQ-039 (`docs/protocol/v2.md` §8): the v1 compatibility shim can be
    /// disabled for soak testing; legacy clients then get an explicit error.
    #[serde(default = "default_true")]
    pub protocol_v1_shim: bool,
}

pub(crate) fn default_socket_path() -> String {
    default_run_dir()
        .join("braid.sock")
        .to_string_lossy()
        .into_owned()
}

fn default_true() -> bool {
    true
}

/// Private per-user run directory (H-003 / INV-10): 0700 on creation, holding
/// the IPC socket, the daemon lock and the notify-helper socket. Nothing in
/// here is world-accessible, unlike the former `/tmp` locations.
///
/// Override with `CONTEXT_BRAID_RUN_DIR` (tests and advanced setups).
#[must_use]
pub fn default_run_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("CONTEXT_BRAID_RUN_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    dirs::data_dir()
        .unwrap_or_else(home_fallback_data_dir)
        .join("ContextBraid")
        .join("run")
}

fn home_fallback_data_dir() -> PathBuf {
    // H-059: never assume `$HOME` exists; fall back to a relative path rather
    // than panicking or silently writing to `/`.
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library/Application Support")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorConfig {
    #[serde(default = "default_favorite_editor")]
    pub favorite: String,
}

pub(crate) fn default_favorite_editor() -> String {
    "zed".into()
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            favorite: default_favorite_editor(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationsConfig {
    #[serde(default)]
    pub notify_when_focused: bool,
    #[serde(default = "default_min_working_ms")]
    pub min_working_ms: u64,
}

pub(crate) fn default_min_working_ms() -> u64 {
    1_200
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            notify_when_focused: false,
            min_working_ms: default_min_working_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BraidConfig {
    pub repos: ReposConfig,
    pub daemon: DaemonConfig,
    #[serde(default)]
    pub editor: EditorConfig,
    #[serde(default)]
    pub auto_download_zip: bool,
    #[serde(default)]
    pub notifications: NotificationsConfig,
}

impl Default for BraidConfig {
    fn default() -> Self {
        Self {
            repos: ReposConfig {
                root_dir: "~/Documents/Repos".into(),
                ignore: default_ignore(),
            },
            daemon: DaemonConfig {
                socket_path: default_socket_path(),
                protocol_v1_shim: true,
            },
            editor: EditorConfig::default(),
            auto_download_zip: false,
            notifications: NotificationsConfig::default(),
        }
    }
}

impl BraidConfig {
    /// Returns the configuration file path for `ContextBraid`.
    ///
    /// Override with `CONTEXT_BRAID_CONFIG_FILE` (tests and advanced setups).
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration path cannot be constructed.
    pub fn config_path() -> Result<PathBuf> {
        if let Ok(p) = std::env::var("CONTEXT_BRAID_CONFIG_FILE")
            && !p.trim().is_empty()
        {
            return Ok(PathBuf::from(p));
        }
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("~/.config"));
        Ok(base.join("contextbraid").join("config.toml"))
    }

    /// Loads the configuration from an explicit path.
    ///
    /// Missing file: returns defaults (without writing). Unparseable file:
    /// returns defaults and preserves the broken file as `<path>.bak`
    /// (H-059) so no user data is lost. Callers that want first-run material-
    /// ization use [`load_or_default`](Self::load_or_default).
    ///
    /// # Errors
    ///
    /// Returns an error only when the backup cannot be written after a parse
    /// failure or serialization of the defaults fails.
    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        // M14: a schema_version-stamped document is v2 — parse it through
        // the v2 module before the (now v2-tolerant) v1 parser.
        if raw.contains("schema_version")
            && let Ok(v2) = crate::config_v2::ConfigV2::parse(&raw)
        {
            return Ok(v2.to_v1());
        }
        match toml::from_str(&raw) {
            Ok(cfg) => Ok(cfg),
            Err(parse_err) => {
                let backup = path.with_extension("toml.bak");
                fs::write(&backup, &raw).with_context(|| {
                    format!("backing up unparseable config to {}", backup.display())
                })?;
                tracing::warn!(
                    "config.toml was unparseable ({parse_err}); restored defaults, original kept at {}",
                    backup.display()
                );
                Ok(Self::default())
            }
        }
    }

    /// Loads the configuration from disk, creating a default file if absent.
    ///
    /// # Errors
    ///
    /// Returns an error if reading, serializing, or parsing the configuration
    /// file fails (after the H-059 backup fallback).
    pub fn load_or_default() -> Result<Self> {
        let path = Self::config_path()?;
        let cfg = Self::load_from(&path)?;
        if !path.exists() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, toml::to_string_pretty(&cfg)?)?;
        }
        Ok(cfg)
    }

    /// Saves the current configuration to an explicit path (atomic tmp+rename
    /// in the same directory, H-059/H-063).
    ///
    /// # Errors
    ///
    /// Returns an error if serializing or writing the configuration file
    /// fails.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, body)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Saves the current configuration to disk (atomic).
    ///
    /// # Errors
    ///
    /// Returns an error if serializing or writing the configuration file fails.
    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        self.save_to(&path)
    }

    #[must_use]
    pub fn resolved_repos_root(&self) -> PathBuf {
        if let Some(stripped) = self.repos.root_dir.strip_prefix("~/")
            && let Some(home) = dirs::home_dir()
        {
            return home.join(stripped);
        }
        PathBuf::from(&self.repos.root_dir)
    }
}

/// Parses a raw v1-shaped configuration document (M14 migration seam).
pub(crate) fn parse_v1(raw: &str) -> std::result::Result<BraidConfig, String> {
    toml::from_str::<BraidConfig>(raw).map_err(|err| err.to_string())
}
