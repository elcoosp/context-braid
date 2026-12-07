//! Notification and log configuration (M15/M38) — split from `config.rs`
//! for the M1 A3 source budget; re-exported through [`crate::config`] so
//! every `braid_model::config::*` path is unchanged.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationsConfig {
    #[serde(default)]
    pub notify_when_focused: bool,
    #[serde(default = "default_min_working_ms")]
    pub min_working_ms: u64,
    /// M38 T2 (`docs/milestones/M38.md`): the daemon-side anti-glitch guard
    /// is configurable per platform — the working-confirmation window
    /// overrides the global `min_working_ms` for these browser/platform ids
    /// (e.g. a provider whose request bursts need a longer window).
    #[serde(default)]
    pub min_working_ms_per_platform: std::collections::BTreeMap<String, u64>,
}

impl NotificationsConfig {
    /// The working-confirmation window for one platform: the per-platform
    /// override when present, else the global default.
    #[must_use]
    pub fn min_working_ms_for(&self, platform: &str) -> u64 {
        self.min_working_ms_per_platform
            .get(platform)
            .copied()
            .unwrap_or(self.min_working_ms)
    }
}

pub(crate) fn default_min_working_ms() -> u64 {
    1_200
}

/// Log output encoding (M15 T1): human `text` lines or one JSON object per
/// event (the "JSON lines option").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    /// `[timestamp] LEVEL target: message field=value` lines (default).
    #[default]
    Text,
    /// One parseable JSON object per event (machine reading, `braid logs --json`).
    Json,
}

/// `[logs]` in v2 (M15, `docs/milestones/M15.md`): structured logging
/// behaviour — format, per-module levels, size+age rotation and the A1
/// redaction policy. Redaction defaults **on**; `debug_unsafe` is an
/// explicit, persisted bypass for developers and defaults **off**.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogsConfig {
    /// Output encoding: human text lines or JSON lines (M15 T1).
    #[serde(default)]
    pub format: LogFormat,
    /// Minimum level for modules without a [`Self::module_levels`] override.
    #[serde(default = "default_log_level")]
    pub default_level: String,
    /// Per-target level overrides, e.g. `"braid_daemon::codec" = "trace"`.
    /// `RUST_LOG` (when set) takes precedence over this map (M15 T1).
    #[serde(default)]
    pub module_levels: BTreeMap<String, String>,
    /// A2: total log footprint cap in MB; the oldest rolls are pruned first.
    #[serde(default = "default_max_total_mb")]
    pub max_total_mb: u32,
    /// Per-file rotation threshold in MB (size+age rolling, M15 T1).
    #[serde(default = "default_rotation_size_mb")]
    pub rotation_size_mb: u32,
    /// A1: redact URL queries, titles and prompts by default.
    #[serde(default = "default_logs_redact")]
    pub redact: bool,
    /// M15 T2: persist the `--debug-unsafe` bypass (raw titles/URLs).
    /// Defaults off — redaction can only be relaxed explicitly.
    #[serde(default)]
    pub debug_unsafe: bool,
    /// Explicit log directory; `None` uses `~/Library/Logs/ContextBraid`
    /// (overridable with `CONTEXT_BRAID_LOG_DIR`).
    #[serde(default)]
    pub dir: Option<String>,
}

pub(crate) fn default_log_level() -> String {
    "info".to_string()
}

pub(crate) fn default_max_total_mb() -> u32 {
    50
}

pub(crate) fn default_rotation_size_mb() -> u32 {
    10
}

pub(crate) fn default_logs_redact() -> bool {
    true
}

/// The level names the daemon understands, ordered low → high.
pub const LOG_LEVELS: [&str; 5] = ["trace", "debug", "info", "warn", "error"];

/// Whether `level` names one of the five known levels (case-insensitive).
#[must_use]
pub fn is_known_level(level: &str) -> bool {
    LOG_LEVELS.contains(&level.to_ascii_lowercase().as_str())
}

impl Default for LogsConfig {
    fn default() -> Self {
        Self {
            format: LogFormat::Text,
            default_level: default_log_level(),
            module_levels: BTreeMap::new(),
            max_total_mb: default_max_total_mb(),
            rotation_size_mb: default_rotation_size_mb(),
            redact: default_logs_redact(),
            debug_unsafe: false,
            dir: None,
        }
    }
}

impl LogsConfig {
    /// Actionable validation problems for this section (M14 T2 shape,
    /// surfaced through `ConfigV2::validate`).
    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if !is_known_level(&self.default_level) {
            problems.push(format!(
                "logs.default_level: unknown level {:?} (known: {})",
                self.default_level,
                LOG_LEVELS.join(", ")
            ));
        }
        for (target, level) in &self.module_levels {
            if !is_known_level(level) {
                problems.push(format!(
                    "logs.module_levels.{target}: unknown level {level:?}"
                ));
            }
        }
        if self.max_total_mb == 0 {
            problems.push("logs.max_total_mb: must be greater than zero".to_string());
        }
        if self.rotation_size_mb == 0 {
            problems.push("logs.rotation_size_mb: must be greater than zero".to_string());
        }
        if self.rotation_size_mb > self.max_total_mb {
            problems.push(
                "logs.rotation_size_mb: must not exceed logs.max_total_mb (the active file \
                 would always be pruned)"
                    .to_string(),
            );
        }
        problems
    }
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            notify_when_focused: false,
            min_working_ms: default_min_working_ms(),
            min_working_ms_per_platform: std::collections::BTreeMap::new(),
        }
    }
}
