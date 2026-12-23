//! Notification and log configuration (M15/M38) — split from `config.rs`
//! for the M1 A3 source budget; re-exported through [`crate::config`] so
//! every `braid_model::config::*` path is unchanged.

use crate::notify_policy::NotificationPolicy;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationsConfig {
    #[serde(default)]
    pub notify_when_focused: bool,
    #[serde(default = "default_min_working_ms")]
    pub min_working_ms: u64,
    /// M91 T4 (`docs/milestones/M91.md`): the "Pause `ContextBraid`" gate.
    /// While `true` the daemon synthesizes **no** notification policies, so
    /// every delivery path (the legacy synthesized policy and the explicit
    /// M110 entries alike) stays quiet until the user resumes. Persisted
    /// with the rest of the config — a pause survives launchd respawns, and
    /// the serde default (`false`) keeps pre-M91 configs behaviour-identical
    /// (the M110 A2 migration rule).
    #[serde(default)]
    pub paused: bool,
    /// M38 T2 (`docs/milestones/M38.md`): the daemon-side anti-glitch guard
    /// is configurable per platform — the working-confirmation window
    /// overrides the global `min_working_ms` for these browser/platform ids
    /// (e.g. a provider whose request bursts need a longer window).
    #[serde(default)]
    pub min_working_ms_per_platform: std::collections::BTreeMap<String, u64>,
    /// M110 T4/A2 (`docs/milestones/M110.md`): the mute duration a mute
    /// request receives when it carries no explicit duration (`0`), applied
    /// consistently by every mute entry point instead of the hard-coded
    /// 30-minute literals.
    #[serde(default = "default_mute_duration_ms")]
    pub mute_duration_ms: u64,
    /// M110 T1/T4: explicit notification policy entries (scopes, kinds,
    /// conditions, actions, digest/rate/escalation). Empty means the legacy
    /// behaviour is synthesized from `notify_when_focused`, so config files
    /// written before M110 keep working unchanged (A2 migration).
    #[serde(default)]
    pub policies: Vec<NotificationPolicy>,
    /// M112 T1 (`docs/milestones/M112.md`): the notification-content gates.
    /// Defaults keep pre-M112 behaviour (titles only, no images), so old
    /// configs are behaviour-identical (the A2 migration rule every
    /// additive config field follows).
    #[serde(default)]
    pub content: NotificationContentConfig,
    /// M112 T2: the optional chart-attachment gate. Off by default — a
    /// notification never carries an image the user did not ask for
    /// (INV-09, least privilege).
    #[serde(default)]
    pub attachment: NotificationAttachmentConfig,
}

/// M112 T1: what a notification may show beyond the conversation title.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationContentConfig {
    /// The adapter-provided turn summary (page-derived, reporter-capped at
    /// 256 chars) becomes the notification body. Off by default: titles
    /// only — page text never reaches the lock screen unasked (PRIVACY.md,
    /// INV-09).
    #[serde(default)]
    pub turn_summary: bool,
}

/// M112 T2: the optional notification imagery.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationAttachmentConfig {
    /// Attach the repo's commit-velocity chart (the M109 content-addressed
    /// PNG served by the M11 snapshot) when the dashboard has rendered one.
    #[serde(default)]
    pub enabled: bool,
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

    /// The effective policy set (M110 T2): the explicit entries when any
    /// are configured, else the legacy-equivalent global policy synthesized
    /// from `notify_when_focused` (T4 migration — old configs keep their
    /// behaviour byte-for-byte).
    ///
    /// M91 T4: while [`Self::paused`] the set is empty — pause is a
    /// daemon-wide gate that outranks every entry, so the decision layer
    /// (`crate::notify_policy::evaluate`) sees "nothing matches" and every
    /// delivery path suppresses.
    #[must_use]
    pub fn effective_policies(&self) -> Vec<NotificationPolicy> {
        if self.paused {
            return Vec::new();
        }
        if self.policies.is_empty() {
            vec![legacy_global_policy(self.notify_when_focused)]
        } else {
            self.policies.clone()
        }
    }
}

pub(crate) fn default_min_working_ms() -> u64 {
    1_200
}

pub(crate) fn default_mute_duration_ms() -> u64 {
    1_800_000
}

/// The legacy-equivalent global policy (M110 T4): unconditional banner +
/// sound delivery; when `notify_when_focused` is `false` (the historic
/// default) it carries the pre-M110 focused-tab suppression as a condition
/// so the migration is behaviour-preserving.
#[must_use]
pub fn legacy_global_policy(notify_when_focused: bool) -> NotificationPolicy {
    NotificationPolicy {
        id: "legacy-global".to_string(),
        scope: crate::notify_policy::PolicyScope::Global,
        kinds: None,
        conditions: crate::notify_policy::PolicyConditions {
            // The pre-M110 rule: hold the alert while the user can see the
            // tab, unless they opted into focused-tab notifications (then
            // the condition is absent and the delivery is unconditional).
            focused: (!notify_when_focused).then_some(false),
            ..crate::notify_policy::PolicyConditions::default()
        },
        actions: vec![
            crate::notify_policy::PolicyAction::Banner,
            crate::notify_policy::PolicyAction::Sound,
        ],
        digest: None,
        rate_limit: None,
        escalation: None,
        enabled: true,
    }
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
            paused: false,
            min_working_ms_per_platform: std::collections::BTreeMap::new(),
            mute_duration_ms: default_mute_duration_ms(),
            policies: Vec::new(),
            content: NotificationContentConfig::default(),
            attachment: NotificationAttachmentConfig::default(),
        }
    }
}

/// M91 T4 (`docs/milestones/M91.md`) — the pause semantics' config gate.
#[cfg(test)]
mod tests {
    use super::*;

    /// M91 T4 — "Pause `ContextBraid`": while paused the effective policy set
    /// is empty, so every delivery path (the legacy synthesized policy and
    /// the explicit M110 entries alike) stays quiet until the user resumes.
    #[test]
    fn paused_yields_no_effective_policies() {
        let mut cfg = NotificationsConfig::default();
        assert!(
            !cfg.effective_policies().is_empty(),
            "the unpaused default must synthesize the legacy global policy"
        );
        cfg.paused = true;
        assert!(
            cfg.effective_policies().is_empty(),
            "a paused daemon must synthesize no policies"
        );
        // Explicit policies do not survive the pause either — pause is a
        // daemon-wide gate, not a filter over entries.
        cfg.policies.push(legacy_global_policy(true));
        assert!(
            cfg.effective_policies().is_empty(),
            "explicit M110 policies must stay gated while paused"
        );
    }

    /// M91 A2 spirit — pre-M91 config files carry no `paused` key; the
    /// serde default must be unpaused so old configs keep their behaviour
    /// byte-for-byte (the M110 migration rule).
    #[test]
    fn paused_defaults_off_through_serde() {
        let legacy: NotificationsConfig =
            toml::from_str("notify_when_focused = false\nmin_working_ms = 1200\n")
                .expect("pre-M91 config parses");
        assert!(!legacy.paused, "a pre-M91 config must be unpaused");
        let explicit: NotificationsConfig = toml::from_str("paused = true\n").expect("parses");
        assert!(explicit.paused, "the key round-trips");
    }
}
