//! Local, first-party configuration (`config.toml`) for the daemon and the
//! native-messaging host.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReposConfig {
    pub root_dir: String,
    #[serde(default = "default_ignore")]
    pub ignore: Vec<String>,
}

fn default_ignore() -> Vec<String> {
    vec![
        ".git".into(),
        "node_modules".into(),
        "target".into(),
        ".build".into(),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default = "default_socket_path")]
    pub socket_path: String,
}

fn default_socket_path() -> String {
    "/tmp/braid.sock".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditorConfig {
    #[serde(default = "default_favorite_editor")]
    pub favorite: String,
}

fn default_favorite_editor() -> String {
    "zed".into()
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            favorite: default_favorite_editor(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationsConfig {
    #[serde(default)]
    pub notify_when_focused: bool,
    #[serde(default = "default_min_working_ms")]
    pub min_working_ms: u64,
}

fn default_min_working_ms() -> u64 {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// # Errors
    ///
    /// Returns an error if the configuration path cannot be constructed.
    pub fn config_path() -> Result<PathBuf> {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("~/.config"));
        Ok(base.join("contextbraid").join("config.toml"))
    }

    /// Loads the configuration from disk, creating a default file if absent.
    ///
    /// # Errors
    ///
    /// Returns an error if reading, serializing, or parsing the configuration file fails.
    pub fn load_or_default() -> Result<Self> {
        let path = Self::config_path()?;
        if !path.exists() {
            let cfg = Self::default();
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, toml::to_string_pretty(&cfg)?)?;
            return Ok(cfg);
        }
        let raw = fs::read_to_string(path)?;
        Ok(toml::from_str(&raw)?)
    }

    /// Saves the current configuration to disk.
    ///
    /// # Errors
    ///
    /// Returns an error if serializing or writing the configuration file fails.
    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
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
