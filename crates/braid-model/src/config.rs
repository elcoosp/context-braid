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
    /// Additional discovery roots (M66 T1, `docs/milestones/M66.md`):
    /// `repos.roots[]`; empty keeps the v1 single-`root_dir` behaviour.
    #[serde(default)]
    pub roots: Vec<String>,
    /// Explicitly pinned repositories (M66 T1): listed even outside any
    /// root, deduplicated against discovery.
    #[serde(default)]
    pub pinned: Vec<String>,
    /// Per-root depth and ignore-glob options (M66 T1), matched by the
    /// root's configured path string.
    #[serde(default)]
    pub root_options: Vec<RootOption>,
    /// Auto-detection sources (M66 T1): editor workspaces and shell cwd
    /// history feed candidate repositories into discovery, so a new user
    /// without `repos.roots[]` still sees repositories (A1). Both sources
    /// read strictly local files; each can be turned off independently
    /// (PRIVACY.md documents the opt-out).
    #[serde(default)]
    pub auto_detect: AutoDetectConfig,
    #[serde(default = "default_ignore")]
    pub ignore: Vec<String>,
}

/// Per-root discovery options (M66 T1): a walk depth (levels below the
/// root; `None` unbounded) and `.gitignore`-style ignore globs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootOption {
    /// The configured root path this option applies to.
    #[serde(default)]
    pub path: String,
    /// Maximum walk depth below the root; absent = unbounded.
    #[serde(default)]
    pub depth: Option<u32>,
    /// `.gitignore`-style ignore glob patterns for this root.
    #[serde(default)]
    pub ignore: Vec<String>,
}

/// Auto-detection sources for the repository discovery engine (M66 T1,
/// `docs/milestones/M66.md`): candidates surface from the editors' own
/// recent-workspace records and the shell `cd` history, then pass through
/// the same `gix::discover` validation as roots and pins. Everything is
/// read locally and never leaves the machine (INV-08); the per-source
/// switches are the privacy opt-out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoDetectConfig {
    /// Master switch: `false` disables auto-detection entirely.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Read the editors' recent-workspace records (the M63 registry-driven
    /// recipes: `JetBrains` `recentProjects.xml`, Sublime sessions).
    #[serde(default = "default_true")]
    pub editors: bool,
    /// Read the shell history's `cd` targets (zsh extended, bash, fish).
    #[serde(default = "default_true")]
    pub shell_history: bool,
}

impl Default for AutoDetectConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            editors: true,
            shell_history: true,
        }
    }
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
    /// User-defined editors (M59 T3, `docs/milestones/M59.md`): direct
    /// argv-template launches, no shell. Empty by default.
    #[serde(default)]
    pub custom: Vec<CustomEditor>,
}

pub(crate) fn default_favorite_editor() -> String {
    "zed".into()
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            favorite: default_favorite_editor(),
            custom: Vec::new(),
        }
    }
}

/// One user-defined editor (M59 T3): launches through a direct argv
/// template — never a shell — with exactly one `{path}` token replaced by
/// the repository path at launch time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomEditor {
    /// Lower-case slug identifying the editor in `editor.favorite`.
    pub id: String,
    /// User-facing display name.
    pub label: String,
    /// Direct argv template; exactly one token carries the `{path}`
    /// placeholder (as the whole token or inline, e.g. `--file={path}`).
    pub command: Vec<String>,
}

impl CustomEditor {
    /// The `{path}` placeholder token (replaced by the repo path).
    pub const PATH_TOKEN: &str = "{path}";

    /// Validates the sandbox contract (M59 T3: "documented and sandboxed
    /// (no shell interpolation)"): a lower-case slug id, a non-empty label
    /// and a bounded argv template whose only substitution is `{path}` —
    /// no token may carry shell metacharacters, and the launch is a direct
    /// process spawn.
    ///
    /// # Errors
    ///
    /// Returns a human-readable reason when any rule is violated.
    pub fn validate(&self) -> Result<(), String> {
        let id = self.id.trim();
        if id.is_empty() || id.len() > 64 {
            return Err("id must be 1..=64 characters".to_string());
        }
        if !id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return Err(
                "id must be a lower-case slug ([a-z0-9_-]) — it is matched case-insensitively"
                    .to_string(),
            );
        }
        if self.label.trim().is_empty() || self.label.len() > 64 {
            return Err("label must be 1..=64 characters".to_string());
        }
        if self.command.is_empty() {
            return Err("command must not be empty".to_string());
        }
        if self.command.len() > 16 {
            return Err("command must not exceed 16 argv tokens".to_string());
        }
        // The launch is a direct process spawn — an argv template that hands
        // the path to a shell would reintroduce interpolation (M59 T3).
        let program = self.command[0]
            .rsplit('/')
            .next()
            .unwrap_or(&self.command[0]);
        if matches!(
            program.to_ascii_lowercase().as_str(),
            "sh" | "bash"
                | "zsh"
                | "fish"
                | "dash"
                | "ksh"
                | "csh"
                | "tcsh"
                | "cmd"
                | "powershell"
                | "pwsh"
        ) {
            return Err(format!(
                "command must not launch a shell ({program:?}) — the template is executed directly, never interpreted"
            ));
        }
        for token in &self.command {
            if token.contains(|c| {
                matches!(
                    c,
                    '|' | '&' | ';' | '<' | '>' | '$' | '`' | '\n' | '\r' | '"' | '\''
                )
            }) {
                return Err(format!(
                    "command token {token:?} carries a shell metacharacter — the launch is a direct process spawn, not a shell"
                ));
            }
        }
        let placeholders = self
            .command
            .iter()
            .filter(|token| token.contains(Self::PATH_TOKEN))
            .count();
        if placeholders != 1 {
            return Err(format!(
                "command must contain exactly one {{path}} token, found {placeholders}"
            ));
        }
        Ok(())
    }

    /// The launch argv for `repo_path`: the template with the single
    /// `{path}` token replaced (the placeholder may also appear as a
    /// `{path}` suffix inside a token, e.g. `--file={path}`).
    #[must_use]
    pub fn launch_argv(&self, repo_path: &std::path::Path) -> Vec<String> {
        let path = repo_path.to_string_lossy().into_owned();
        self.command
            .iter()
            .map(|token| {
                if token == Self::PATH_TOKEN {
                    path.clone()
                } else {
                    token.replace(Self::PATH_TOKEN, &path)
                }
            })
            .collect()
    }
}

/// `[terminals]` in the runtime config (M57 T4, `docs/milestones/M57.md`):
/// the user's preferred terminal, resolved through the platform registry
/// and used everywhere the daemon used to hard-code Terminal.app. The
/// mirror of `config_v2::TerminalsV2` on the v1 runtime shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalsConfig {
    /// Registry id of the preferred terminal (`terminal-app` default).
    #[serde(default = "default_terminal")]
    pub default: String,
}

pub(crate) fn default_terminal() -> String {
    "terminal-app".into()
}

impl Default for TerminalsConfig {
    fn default() -> Self {
        Self {
            default: default_terminal(),
        }
    }
}

pub use crate::config_notify::{LogFormat, LogsConfig, NotificationsConfig};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BraidConfig {
    pub repos: ReposConfig,
    pub daemon: DaemonConfig,
    #[serde(default)]
    pub editor: EditorConfig,
    /// M57 T4: the preferred terminal for open/focus actions.
    #[serde(default)]
    pub terminals: TerminalsConfig,
    #[serde(default)]
    pub auto_download_zip: bool,
    /// M100 T1/T3 (`docs/milestones/M100.md`): the Spotlight donation gate —
    /// "`CoreSpotlight` donations with privacy controls (titles/metadata only,
    /// opt-in), deletion on removal" and "Respect \"do not index\" setting".
    /// Opt-in (the M14 T4 privacy default): nothing is donated to the
    /// system Spotlight index until the user enables it, and the app's
    /// indexer deletes every donated item on the disable path.
    #[serde(default)]
    pub spotlight_indexing: bool,
    #[serde(default)]
    pub notifications: NotificationsConfig,
}

impl Default for BraidConfig {
    fn default() -> Self {
        Self {
            repos: ReposConfig {
                root_dir: "~/Documents/Repos".into(),
                roots: Vec::new(),
                pinned: Vec::new(),
                root_options: Vec::new(),
                auto_detect: AutoDetectConfig::default(),
                ignore: default_ignore(),
            },
            daemon: DaemonConfig {
                socket_path: default_socket_path(),
                protocol_v1_shim: true,
            },
            editor: EditorConfig::default(),
            terminals: TerminalsConfig::default(),
            auto_download_zip: false,
            spotlight_indexing: false,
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

    /// The expanded discovery roots (M66 T1): `repos.roots[]` when set,
    /// falling back to the single v1 `root_dir`; each root's `RootOption`
    /// (matched by configured path string) contributes its depth and ignore
    /// globs.
    #[must_use]
    pub fn resolved_roots(&self) -> Vec<RepoRootSpec> {
        let raw: Vec<String> = if self.repos.roots.is_empty() {
            vec![self.repos.root_dir.clone()]
        } else {
            self.repos.roots.clone()
        };
        raw.into_iter()
            .map(|root| {
                let option = self.repos.root_options.iter().find(|opt| opt.path == root);
                RepoRootSpec {
                    path: expand_tilde(&root),
                    depth: option.and_then(|opt| opt.depth),
                    ignore: option.map_or_else(Vec::new, |opt| opt.ignore.clone()),
                }
            })
            .collect()
    }

    /// The expanded pinned repository paths (M66 T1).
    #[must_use]
    pub fn resolved_pinned(&self) -> Vec<PathBuf> {
        self.repos.pinned.iter().map(|p| expand_tilde(p)).collect()
    }
}

/// One expanded repository root for the discovery engine (M66 T1). The
/// daemon maps this onto the `braid-git` discovery engine's `RepoRoot`
/// (`braid-model` never depends on `braid-git`, M1 A4 direction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRootSpec {
    /// Expanded root path (`~` resolved).
    pub path: PathBuf,
    /// Walk depth below the root; `None` = unbounded.
    pub depth: Option<u32>,
    /// `.gitignore`-style ignore globs for this root.
    pub ignore: Vec<String>,
}

/// Expands a leading `~/` against the user's home directory.
fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

/// Parses a raw v1-shaped configuration document (M14 migration seam).
pub(crate) fn parse_v1(raw: &str) -> std::result::Result<BraidConfig, String> {
    toml::from_str::<BraidConfig>(raw).map_err(|err| err.to_string())
}
