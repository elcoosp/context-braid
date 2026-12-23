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
    /// M114 T1/A2 (`docs/milestones/M114.md`): the sound pipeline — per-kind
    /// sound selection with `silent` and named custom files, plus the
    /// rapid-repeat rate limit. Defaults keep pre-M114 behaviour (every
    /// banner plays the system sound), so old configs are behaviour-identical
    /// (the A2 migration rule).
    #[serde(default)]
    pub sound: NotificationSoundConfig,
    /// M115 T2 (`docs/milestones/M115.md`): the lifecycle windows — how
    /// long a transient kind's delivered banner lives before the daemon
    /// withdraws it. Defaults keep pre-M115 behaviour (banners age out by
    /// the system only), so old configs are behaviour-identical (the A2
    /// migration rule).
    #[serde(default)]
    pub lifecycle: NotificationLifecycleConfig,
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

/// M115 T2 (`docs/milestones/M115.md`): the notification lifecycle windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationLifecycleConfig {
    /// How long a transient (non-critical) kind's delivered banner lives
    /// before the daemon withdraws it with the `expired` reason (T2:
    /// "Expiry for transient kinds"). `0` disables expiry — banners age
    /// out by the system only, the pre-M115 behaviour.
    #[serde(default = "default_expire_transient_ms")]
    pub expire_transient_ms: u64,
}

impl Default for NotificationLifecycleConfig {
    fn default() -> Self {
        Self {
            expire_transient_ms: default_expire_transient_ms(),
        }
    }
}

/// The M115 default transient expiry: ten minutes — long enough for a
/// completion banner to be seen, short enough that the Notification Center
/// does not accumulate stale `zip_ready`/`turn_complete` history.
#[must_use]
pub fn default_expire_transient_ms() -> u64 {
    600_000
}

/// M112 T2: the optional notification imagery.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationAttachmentConfig {
    /// Attach the repo's commit-velocity chart (the M109 content-addressed
    /// PNG served by the M11 snapshot) when the dashboard has rendered one.
    #[serde(default)]
    pub enabled: bool,
}

/// M114 T1 (`docs/milestones/M114.md`): one user-chosen alert sound — the
/// system default, silence, or a named custom sound file. The config form
/// is a plain string: `"system"`, `"silent"`, or a file name like
/// `"Submarine.aiff"` (any other string is the file name).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SoundChoice {
    /// The platform default alert sound (pre-M114 behaviour).
    #[serde(rename = "system")]
    #[default]
    System,
    /// No sound for this kind/policy.
    #[serde(rename = "silent")]
    Silent,
    /// A named sound file (app bundle or `~/Library/Sounds`).
    Named(String),
}

impl Serialize for SoundChoice {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::System => serializer.serialize_str("system"),
            Self::Silent => serializer.serialize_str("silent"),
            Self::Named(name) => serializer.serialize_str(name),
        }
    }
}

impl<'de> Deserialize<'de> for SoundChoice {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(match raw.as_str() {
            "system" => Self::System,
            "silent" => Self::Silent,
            _ => Self::Named(raw),
        })
    }
}

/// The sound file extensions macOS `UNNotificationSound` accepts (Apple's
/// supported alert formats). One list, shared by the model validator and
/// the platform resolver — a braid-platform test pins it to the resolver.
pub const SOUND_FILE_EXTENSIONS: [&str; 4] = ["aiff", "aif", "wav", "caf"];

/// The per-kind keys `notifications.sound.per_kind` understands: the
/// `snake_case` names of the platform `AlertKind` vocabulary (a
/// braid-platform drift-guard test pins the list to the enum).
pub const ALERT_KIND_NAMES: [&str; 9] = [
    "needs_attention",
    "zip_ready",
    "turn_complete",
    "drop_inbox_zip",
    "task_review",
    "task_failed",
    "ci_failed",
    "ci_succeeded",
    "pr_update",
];

/// Validates a named custom sound's *shape*: a non-empty plain file name
/// with a supported extension — never a path with separators or traversal
/// (the existence check happens at resolution time, where the file system
/// is reachable).
///
/// # Errors
///
/// A message naming the offending aspect when the name cannot be a
/// `UNNotificationSound` resource.
pub fn valid_custom_sound_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("sound file name must not be blank".to_string());
    }
    if name.len() > 128 || name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(format!(
            "sound file name {name:?} must be a plain file name (no path separators)"
        ));
    }
    let extension = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if !SOUND_FILE_EXTENSIONS.contains(&extension.as_str()) {
        return Err(format!(
            "sound file {name:?} must have one of the supported extensions: {}",
            SOUND_FILE_EXTENSIONS.join(", ")
        ));
    }
    Ok(())
}

pub(crate) fn default_sound_rate_limit_ms() -> u64 {
    1_000
}

/// M114 T1 (`docs/milestones/M114.md`): the sound a notification plays —
/// the payload vocabulary the daemon stamps and every front-end renders
/// (the app channel, the one-shot helper, the protocol `sound.preview`
/// result). The serde form mirrors the payload JSON: `"system"`,
/// `"silent"` or `{"named": "Submarine.aiff"}`.
///
/// Lives model-side (like [`crate::snooze::SnoozePreset`]) because the
/// wire types carry it and the dependency direction is model ← proto ←
/// platform.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationSound {
    /// The platform default alert sound (the pre-M114 behaviour, and the
    /// serde default so pre-M114 payloads keep playing).
    #[default]
    System,
    /// No sound at all — the user's per-kind choice, a rate-limited rapid
    /// repeat, or a missing custom file (honest degrade, INV-15).
    Silent,
    /// A named sound file (app bundle or `~/Library/Sounds`).
    Named(String),
}

impl SoundChoice {
    /// The config-string form (`system` / `silent` / the file name) for the
    /// wire views that echo the configured choice back as a plain string.
    #[must_use]
    pub fn choice_string(&self) -> String {
        match self {
            Self::System => "system".to_string(),
            Self::Silent => "silent".to_string(),
            Self::Named(name) => name.clone(),
        }
    }
}

impl NotificationSound {
    /// The config-string form (`system` / `silent` / the file name) for
    /// wire results that echo the choice back as a plain string.
    #[must_use]
    pub fn choice_string(&self) -> String {
        match self {
            Self::System => "system".to_string(),
            Self::Silent => "silent".to_string(),
            Self::Named(name) => name.clone(),
        }
    }
}

/// M114 T2/A2: the `[notifications.sound]` section — the default choice for
/// kinds without an override, the per-kind overrides, and the rapid-repeat
/// window (T2: "rate-limit rapid repeats"; a second sound for the same
/// repo+kind inside the window stays silent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationSoundConfig {
    /// The choice for every kind without a `per_kind` entry (the pre-M114
    /// behaviour is `system`).
    #[serde(default)]
    pub default: SoundChoice,
    /// Per-kind overrides keyed by the `AlertKind` snake name; unknown keys
    /// are validation problems (A2), never silently ignored.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub per_kind: std::collections::BTreeMap<String, SoundChoice>,
    /// The minimum gap between two audible sounds for the same repo+kind
    /// (T2). `0` disables nothing — zero is rejected by the validation.
    #[serde(default = "default_sound_rate_limit_ms")]
    pub rate_limit_ms: u64,
}

impl Default for NotificationSoundConfig {
    fn default() -> Self {
        Self {
            default: SoundChoice::System,
            per_kind: std::collections::BTreeMap::new(),
            rate_limit_ms: default_sound_rate_limit_ms(),
        }
    }
}

impl NotificationSoundConfig {
    /// The configured choice for one alert kind: its per-kind override when
    /// present, else the section default.
    #[must_use]
    pub fn choice_for(&self, kind: &str) -> &SoundChoice {
        self.per_kind.get(kind).unwrap_or(&self.default)
    }

    /// Actionable validation problems for the section (the M14 shape,
    /// surfaced through `ConfigV2::validate` → `config.describe.problems`):
    /// unknown per-kind keys, malformed custom file names, a zero rate
    /// window.
    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.rate_limit_ms == 0 {
            problems.push(
                "notifications.sound.rate_limit_ms: must be greater than zero (0 cannot be \
                 disabled; silence the kinds you want quiet)"
                    .to_string(),
            );
        }
        for (kind, choice) in &self.per_kind {
            if !ALERT_KIND_NAMES.contains(&kind.as_str()) {
                problems.push(format!(
                    "notifications.sound.per_kind.{kind}: unknown alert kind (known: {})",
                    ALERT_KIND_NAMES.join(", ")
                ));
            }
            if let SoundChoice::Named(name) = choice
                && let Err(reason) = valid_custom_sound_name(name)
            {
                problems.push(format!("notifications.sound.per_kind.{kind}: {reason}"));
            }
        }
        if let SoundChoice::Named(name) = &self.default
            && let Err(reason) = valid_custom_sound_name(name)
        {
            problems.push(format!("notifications.sound.default: {reason}"));
        }
        problems
    }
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
        // M114 A2: the legacy policy has no per-policy sound override — the
        // `[notifications.sound]` section decides (behaviour-preserving).
        sound: None,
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
            sound: NotificationSoundConfig::default(),
            lifecycle: NotificationLifecycleConfig::default(),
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

    /// M114 A2 (`docs/milestones/M114.md`: "Sounds configurable per kind and
    /// per policy"): the defaults keep pre-M114 behaviour — every kind plays
    /// the system sound through the banner, no per-kind overrides, and the
    /// rapid-repeat rate limit has a sane window.
    #[test]
    fn sound_defaults_keep_pre_m114_behavior() {
        let cfg = NotificationsConfig::default();
        assert!(matches!(cfg.sound.default, SoundChoice::System));
        assert!(cfg.sound.per_kind.is_empty(), "no per-kind overrides");
        assert_eq!(cfg.sound.rate_limit_ms, default_sound_rate_limit_ms());
        let legacy: NotificationsConfig =
            toml::from_str("notify_when_focused = false\n").expect("pre-M114 config parses");
        assert!(
            matches!(legacy.sound.default, SoundChoice::System),
            "a pre-M114 config must default to the system sound (A2 migration)"
        );
    }

    /// M114 T1 ("allow `silent` and … optional custom sound files"): the
    /// choice parses from its string config form — `system`, `silent`, and
    /// any other string is a named sound file.
    #[test]
    fn sound_choice_parses_the_string_forms() {
        let system: SoundChoice = serde_json::from_str("\"system\"").expect("system parses");
        let silent: SoundChoice = serde_json::from_str("\"silent\"").expect("silent parses");
        let named: SoundChoice =
            serde_json::from_str("\"Submarine.aiff\"").expect("a file name parses");
        assert!(matches!(system, SoundChoice::System));
        assert!(matches!(silent, SoundChoice::Silent));
        assert!(
            matches!(named, SoundChoice::Named(ref name) if name == "Submarine.aiff"),
            "the file name becomes a named choice"
        );
    }

    /// M114 A2: `[notifications.sound]` validates — unknown per-kind keys,
    /// malformed sound file names and a zero rate window are actionable
    /// problems (the `config.describe` shape), never silently ignored.
    #[test]
    fn sound_config_validates_keys_values_and_window() {
        let mut cfg = NotificationsConfig::default();
        cfg.sound.rate_limit_ms = 0;
        let problems = cfg.sound.validate();
        assert!(
            problems
                .iter()
                .any(|p| p.contains("notifications.sound.rate_limit_ms")),
            "a zero rate window is a problem: {problems:?}"
        );

        let mut cfg = NotificationsConfig::default();
        cfg.sound
            .per_kind
            .insert("not_a_kind".to_string(), SoundChoice::System);
        cfg.sound.per_kind.insert(
            "ci_failed".to_string(),
            SoundChoice::Named("evil.mp3".into()),
        );
        let problems = cfg.sound.validate();
        assert!(
            problems.iter().any(|p| p.contains("per_kind.not_a_kind")),
            "an unknown per-kind key is a problem: {problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("per_kind.ci_failed")),
            "a sound file with an unsupported extension is a problem: {problems:?}"
        );
    }

    /// M114 A2 ("per policy"): a policy may carry its own sound choice —
    /// the winning policy's choice outranks `[notifications.sound]` (the
    /// resolution order the daemon resolves). `None` keeps the per-kind
    /// default.
    #[test]
    fn policy_sound_override_round_trips() {
        let policy = NotificationPolicy {
            id: "ci-loud".to_string(),
            scope: crate::notify_policy::PolicyScope::Global,
            kinds: None,
            conditions: crate::notify_policy::PolicyConditions::default(),
            actions: vec![crate::notify_policy::PolicyAction::Banner],
            digest: None,
            rate_limit: None,
            escalation: None,
            enabled: true,
            sound: Some(SoundChoice::Named("Submarine.aiff".to_string())),
        };
        let encoded = toml::to_string(&policy).expect("policy serializes");
        assert!(encoded.contains("sound"), "the override rides the TOML");
        let decoded: NotificationPolicy = toml::from_str(&encoded).expect("policy parses back");
        assert_eq!(decoded.sound, policy.sound);
    }
}
