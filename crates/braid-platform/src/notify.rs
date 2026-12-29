//! Localized notification copy: platform detection and body cleanup for agent
//! alerts (INV-07 — no hard-coded language in user-visible strings).

use crate::locale::init_system_locale;
use crate::platform_registry::{PLATFORMS, host_matches_domain};

/// The alert categories the daemon can raise for a tab.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    #[default]
    NeedsAttention,
    ZipReady,
    TurnComplete,
    DropInboxZip,
    /// M43 T3 (`docs/milestones/M43.md`): a coding-agent task finished and
    /// waits for the user's review; the payload URL deep-links to the PR.
    TaskReview,
    /// M43 T3: a coding-agent task failed; the payload URL deep-links to
    /// the task page.
    TaskFailed,
    /// M75 T3 (`docs/milestones/M75.md`): CI failed on a repository's
    /// checked-out branch; the payload URL deep-links to the failing check.
    CiFailed,
    /// M81 T2 (`docs/milestones/M81.md`): a watched workflow run finished
    /// green; the payload URL deep-links to the run ("Open run" action).
    CiSucceeded,
    /// M76 T3 (`docs/milestones/M76.md`): a pull-request event on the
    /// branch's PR — review requested / approved / changes requested /
    /// merged; the payload URL deep-links to the PR.
    PrUpdate,
}

impl AlertKind {
    /// The stable `snake_case` wire name — the `[notifications.sound]`
    /// per-kind map's key vocabulary (M114 A2) and the payload `kind`
    /// JSON value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NeedsAttention => "needs_attention",
            Self::ZipReady => "zip_ready",
            Self::TurnComplete => "turn_complete",
            Self::DropInboxZip => "drop_inbox_zip",
            Self::TaskReview => "task_review",
            Self::TaskFailed => "task_failed",
            Self::CiFailed => "ci_failed",
            Self::CiSucceeded => "ci_succeeded",
            Self::PrUpdate => "pr_update",
        }
    }
}

/// The kind's localized human label (INV-07: every user-visible string
/// resolves through the catalog — the M114 preview copy names the kind
/// through this helper, never a hard-coded language).
#[must_use]
pub fn alert_kind_label(kind: AlertKind, locale: &str) -> String {
    match kind {
        AlertKind::NeedsAttention => {
            rust_i18n::t!("notif.status.needs_attention", locale = locale).to_string()
        }
        AlertKind::ZipReady => rust_i18n::t!("notif.status.zip_ready", locale = locale).to_string(),
        AlertKind::TurnComplete => {
            rust_i18n::t!("notif.status.turn_complete", locale = locale).to_string()
        }
        AlertKind::DropInboxZip => {
            rust_i18n::t!("notif.status.drop_inbox_zip", locale = locale).to_string()
        }
        AlertKind::TaskReview => {
            rust_i18n::t!("notif.status.task_review", locale = locale).to_string()
        }
        AlertKind::TaskFailed => {
            rust_i18n::t!("notif.status.task_failed", locale = locale).to_string()
        }
        AlertKind::CiFailed => rust_i18n::t!("notif.status.ci_failed", locale = locale).to_string(),
        AlertKind::CiSucceeded => {
            rust_i18n::t!("notif.status.ci_succeeded", locale = locale).to_string()
        }
        AlertKind::PrUpdate => rust_i18n::t!("notif.status.pr_update", locale = locale).to_string(),
    }
}

/// M112 T3 (`docs/milestones/M112.md`): the interruption level a
/// notification carries — "Time-sensitive vs passive interruption levels
/// by kind". `TimeSensitive` may break through Focus when the user allows
/// time-sensitive alerts; `Passive` never lights up the screen or plays a
/// sound (it lands in the notification history); `Active` behaves like a
/// plain banner. The wire name is the UN level in `snake_case` so the Swift
/// twin maps it 1:1 onto `UNNotificationInterruptionLevel`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptionLevel {
    /// Lands silently in the history (the informational kinds).
    Passive,
    /// A plain banner with sound (the interactive review kinds and the
    /// serde default, which keeps pre-M112 argv payloads banner-shaped).
    #[default]
    Active,
    /// May break through Focus (the kinds that demand a human).
    TimeSensitive,
}

/// M112 T2: what kind of image rides a notification as an optional
/// attachment (`UNNotificationAttachment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    /// The repo's commit-velocity chart (the M109 content-addressed PNG).
    Sparkline,
}

/// M112 T2: an optional image attachment — the path of an already-rendered
/// content-addressed chart the app attaches via `UNNotificationAttachment`.
/// The daemon only fills this when `[notifications.attachments] enabled`,
/// so the default keeps notifications text-only (INV-09).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotificationAttachment {
    /// Filesystem path of the rendered PNG (the graphics cache is a
    /// per-user 0700 dir, readable by the same user's app).
    pub path: String,
    pub kind: AttachmentKind,
}

/// M112 T1: the finalized localized copy the daemon renders once and every
/// front-end reuses — "many front-ends, one brain": the app channel and the
/// one-shot argv transport both carry it, so the copy (locale, suffix
/// cleanup, truncation) is decided in exactly one place.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RenderedCopy {
    pub title: String,
    pub subtitle: String,
    pub body: String,
}

/// Everything the notification pipeline needs to render and deliver an alert.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotificationPayload {
    pub repo_name: String,
    pub browser: String,
    pub window_id: i64,
    pub tab_id: i64,
    pub url: String,
    pub kind: AlertKind,
    pub raw_title: String,
    /// M112 T1/A2: the stable session id the reporter published (M72) —
    /// notifications for the same session stack in one thread (A2);
    /// `None` for reporters predating the field (the repo thread remains).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// M112 T1: the adapter-provided turn summary (metadata only, capped at
    /// 256 chars by the reporter) — the body line when the user opts in via
    /// `[notifications.content] turn_summary` (PRIVACY.md: titles by
    /// default, page-derived text never on the lock screen unasked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// M112 T1: the relevance score (0–100) the delivery tail computed, so
    /// the attention surfaces (M116) and clients can rank without
    /// re-deriving it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relevance: Option<u8>,
    /// M112 T3: the interruption level by kind (defaults to `Active` so a
    /// pre-M112 payload keeps its banner behaviour).
    #[serde(default)]
    pub interruption: InterruptionLevel,
    /// M112 T2: the optional chart attachment (present only when the user
    /// enabled `[notifications.attachments]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<NotificationAttachment>,
    /// M112 T1: the finalized localized copy stamped by the daemon —
    /// `None` for payloads that predate the field or were not stamped (the
    /// one-shot renders lazily in that case, exactly as before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered: Option<RenderedCopy>,
    /// M113 T1 (`docs/milestones/M113.md`): the per-kind action set the
    /// daemon resolved and stamped — each view carries the semantic action
    /// (with its resolved durations/ids) plus the rendered localized label
    /// (A2). Empty for payloads that predate the field: the front-ends
    /// fall back to the legacy two-button category exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<NotificationActionView>,
    /// M114 T1/A2 (`docs/milestones/M114.md`): the sound the daemon
    /// resolved from `[notifications.sound]` (per-kind selection, `silent`
    /// or a named custom file) — the one sound decision, stamped so the app
    /// channel and the one-shot helper play the same thing. `System` for
    /// payloads that predate the field (the pre-M114 default sound). A
    /// `Passive` interruption is system-suppressed, so its sound never
    /// plays (A1) — see [`crate::sound::effective_sound`].
    #[serde(default)]
    pub sound: crate::sound::NotificationSound,
    /// M115 T1 (`docs/milestones/M115.md`): the stable
    /// `(session, turn, kind)` identifier the daemon stamped from the
    /// delivery's dedup id — the notification-center identity the update-
    /// in-place rule keys on (A2: a re-notify under the same identifier
    /// replaces the banner, never stacks one). Empty for payloads that
    /// predate the field (the legacy per-tab identity the transports
    /// render).
    #[serde(default)]
    pub identifier: String,
    /// M115 T2: the per-notification summary argument the Notification
    /// Center's grouped stack renders under the session thread — the
    /// localized kind label, stamped like the copy so every transport
    /// serves the same grouping text. `None` for payloads that predate
    /// the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_argument: Option<String>,
}

/// M115 T1: why a withdrawal happened — the stable reason token the
/// withdrawal push carries (the M110 suppress-reason convention: stable,
/// comparable, user-content-free).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WithdrawalReason {
    /// The user focused the tab (A1: the banner is answered).
    #[default]
    Focus,
    /// The agent resumed working — a new turn started and the previous
    /// turn's banners are stale.
    Resume,
    /// The repo was muted; every live banner for it goes.
    Mute,
    /// The session ended (archived or swept past its TTL).
    SessionEnd,
    /// A transient kind aged past its configured expiry window.
    Expired,
}

impl WithdrawalReason {
    /// The stable `snake_case` wire token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::Resume => "resume",
            Self::Mute => "mute",
            Self::SessionEnd => "session_end",
            Self::Expired => "expired",
        }
    }
}

/// M115 T1: the withdrawal the lifecycle manager emits — the identifiers
/// to `removeDeliveredNotifications` and the trigger that asked for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotificationWithdrawal {
    /// The stable identifiers to remove (the stamped
    /// [`NotificationPayload::identifier`] values).
    pub identifiers: Vec<String>,
    /// The trigger (A1 focus, resume, mute, session end, expiry).
    pub reason: WithdrawalReason,
}

/// M115 T3: one recorded lifecycle op — the sequence the fake notifier
/// keeps so deterministic tests assert the add/update/remove order, not
/// just the final set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleOp {
    /// A payload was delivered (the `notify` call). Boxed: the payload
    /// dwarfs the withdrawal variant (clippy `large_enum_variant`).
    Delivered(Box<NotificationPayload>),
    /// A withdrawal was issued (the `withdraw` call).
    Withdrawn(NotificationWithdrawal),
}

/// M35 T3 (`docs/milestones/M35.md`): the detector is a registry lookup —
/// platform identities, hosts and AI Mode rules come from
/// `registry/platforms.yaml` via [`crate::platform_registry`], never a
/// hard-coded table (A3). Host semantics stay exact (M0 H-044): a host
/// matches when it equals the entry or is a subdomain of it, so
/// `z.ai.evil.com` and `buzz.ai` never match; Google AI Mode covers the
/// ccTLD variants and the `udm=50` deep link through the registry's
/// `aiMode` rules. Raycast-only identities are not notification labels
/// until they gain extension coverage (M36 port wave).
/// The registry-driven platform label for a tab URL (M35 T3): the public
/// seam consumed by the notification pipeline, the registry bench and the
/// chaos rig.
#[must_use]
pub fn detect_platform_label(url: &str) -> Option<&'static str> {
    detect_platform_entry(url).map(|entry| entry.display_name)
}

/// The registry entry whose host/path rules classify `url` — the same
/// M35 T3 lookup [`detect_platform_label`] renders, exposing the whole
/// entry for consumers that need more than the display name (the M112
/// suffix cleanup reads `title_suffixes`). Host semantics stay exact
/// (M0 H-044); Raycast-only identities are not agent labels until they
/// gain extension coverage (M36 port wave).
#[must_use]
pub fn detect_platform_entry(
    url: &str,
) -> Option<&'static crate::platform_registry::PlatformEntry> {
    let host = url_host(url)?;
    let path = url_path(url);
    let lower = url.to_lowercase();
    for entry in PLATFORMS {
        if entry.raycast_only {
            continue;
        }
        let host_matched = entry
            .hosts
            .iter()
            .chain(
                entry
                    .ai_mode
                    .iter()
                    .flat_map(|ai| ai.additional_hosts.iter()),
            )
            .any(|domain| host_matches_domain(&host, domain));
        if !host_matched {
            continue;
        }
        // M43 T2: path-scoped entries (the wave-3 coding agents on shared
        // hosts, e.g. `github.com/copilot/*`) classify only their own
        // surfaces — a plain github.com page is never "Copilot". Mirrors the
        // TS registry lookup's pattern-first, paths-second semantics.
        if !entry.paths.is_empty() && !entry.paths.iter().any(|prefix| path.starts_with(prefix)) {
            continue;
        }
        match &entry.ai_mode {
            Some(ai) => {
                let ai_path = ai.paths.iter().any(|prefix| path.starts_with(prefix))
                    || (path.starts_with(ai.search_path) && lower.contains(ai.deep_link_param));
                if ai_path {
                    return Some(entry);
                }
            }
            None => return Some(entry),
        }
    }
    None
}

/// Lowercase host of a URL-ish string, tolerating scheme-less inputs.
fn url_host(url: &str) -> Option<String> {
    let lower = url.trim().to_lowercase();
    let after_scheme = lower
        .split_once("://")
        .map_or(lower.as_str(), |(_, rest)| rest);
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.split_once(':').map_or(host, |(h, _)| h);
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Path portion of a URL-ish string (empty when absent).
fn url_path(url: &str) -> String {
    let lower = url.trim().to_lowercase();
    let after_scheme = lower
        .split_once("://")
        .map_or(lower.as_str(), |(_, rest)| rest);
    let after_host = after_scheme.split_once('/').map_or("", |(_, rest)| rest);
    let path = after_host
        .split_once('?')
        .map_or(after_host, |(p, _)| p)
        .split_once('#')
        .map_or(
            after_host.split_once('?').map_or(after_host, |(p, _)| p),
            |(p, _)| p,
        );
    format!("/{path}")
}

#[cfg(test)]
mod platform_detection_tests {
    use super::detect_platform_label;

    /// M0 test list: "`detect_platform_label` rejects `buzz.ai` and
    /// `z.ai.evil.com`, accepts `chat.z.ai` and `google.ca` AI-mode URLs
    /// (H-044)."
    #[test]
    fn platform_detection_is_exact_host() {
        assert_eq!(
            detect_platform_label("https://chat.z.ai/c/123"),
            Some("Z.ai")
        );
        assert_eq!(detect_platform_label("https://z.ai"), Some("Z.ai"));
        assert_eq!(detect_platform_label("https://buzz.ai"), None);
        assert_eq!(detect_platform_label("https://z.ai.evil.com/c/1"), None);
        assert_eq!(detect_platform_label("https://notz.ai"), None);
        assert_eq!(
            detect_platform_label("https://www.google.com/search?q=test&udm=50"),
            Some("Google AI")
        );
        assert_eq!(
            detect_platform_label("https://www.google.ca/search?q=test&udm=50"),
            Some("Google AI"),
            "ccTLD variants match (H-044)"
        );
        assert_eq!(
            detect_platform_label("https://www.google.fr/search?q=x&udm=50"),
            Some("Google AI")
        );
        assert_eq!(
            detect_platform_label("https://google.evil.com/search?udm=50"),
            None
        );
        assert_eq!(
            detect_platform_label("https://www.google.com/search?q=plain"),
            None,
            "a plain search is not AI mode"
        );
        assert_eq!(
            detect_platform_label("https://chat.deepseek.com/a"),
            Some("DeepSeek")
        );
        assert_eq!(
            detect_platform_label("https://chat.qwen.ai/c"),
            Some("Qwen")
        );
        assert_eq!(
            detect_platform_label("https://gemini.google.com/app"),
            Some("Gemini")
        );
        assert_eq!(detect_platform_label("not a url"), None);
        assert_eq!(detect_platform_label(""), None);
    }

    /// M35 A2 (`docs/milestones/M35.md`): "Look-alike hosts (`buzz.ai`,
    /// `z.ai.evil.com`) are not classified as Z.ai (tests)" — pinned against
    /// the registry-driven detector.
    #[test]
    fn m35_a2_look_alike_hosts_never_classify() {
        assert_eq!(detect_platform_label("https://buzz.ai/c/1"), None);
        assert_eq!(detect_platform_label("https://z.ai.evil.com/c/1"), None);
        assert_eq!(detect_platform_label("https://notz.ai/c/1"), None);
        assert_eq!(
            detect_platform_label("https://deepseek.com.evil.io/a"),
            None
        );
        assert_eq!(
            detect_platform_label("https://qwen.ai.evil.example/c"),
            None
        );
        assert_eq!(
            detect_platform_label("https://chat.z.ai.evil.example/c/1"),
            None
        );
    }

    /// M35 A1 (`docs/milestones/M35.md`): the detector is a registry lookup —
    /// every registry entry carrying an adapter is reachable through it, and
    /// the notification labels come from the registry display names.
    #[test]
    fn m35_a1_detector_is_registry_driven() {
        let adapter_entries: Vec<_> = crate::platform_registry::PLATFORMS
            .iter()
            .filter(|entry| entry.adapter.is_some())
            .collect();
        assert_eq!(
            adapter_entries.len(),
            16,
            "bundled adapter corpus (M42 wave 2: + 4 chat agents; M43 wave 3: + 4 coding agents)"
        );
        for entry in adapter_entries {
            let host = entry.hosts.first().copied().unwrap_or("");
            // AI-mode platforms need their deep link to count as agent
            // pages; path-scoped entries (M43 wave 3, e.g. /copilot) probe
            // their own path prefix.
            let probe = if entry.ai_mode.is_some() {
                format!("https://{host}/search?q=x&udm=50")
            } else {
                let path = entry.paths.first().copied().unwrap_or("/");
                format!("https://{host}{path}")
            };
            assert_eq!(
                detect_platform_label(&probe),
                Some(entry.display_name),
                "platform {} reachable from the detector",
                entry.id
            );
        }
    }
}

fn format_browser_label(browser: &str) -> String {
    let b = browser.trim();
    if b.is_empty() {
        return "Browser".to_string();
    }
    let mut chars = b.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Browser".to_string(),
    }
}

/// M112 T1/A1 (`docs/milestones/M112.md`): the vendor suffix cleanup is
/// registry-driven — the platform's `titleSuffixes` come from
/// `registry/platforms.yaml` (generated into [`PLATFORMS`]), never a
/// literal list in code (A1: "no vendor-specific suffix lists in code").
/// The suffixes strip only when the payload URL classifies as that
/// platform: the adapters provide conversation titles (T1), so an
/// unclassifiable URL keeps its title verbatim.
fn clean_notification_body(raw_title: &str, kind: AlertKind, url: &str, locale: &str) -> String {
    let mut s = raw_title.trim().to_string();
    if let Some(platform) = detect_platform_entry(url) {
        let suffixes = platform.title_suffixes;
        // Stripping is idempotent per suffix, and one strip can reveal
        // another ("X - Z.ai - Qwen" never happens, but the ordering is
        // data, not ours) — run the full list repeatedly until stable.
        loop {
            let before = s.clone();
            for suffix in suffixes {
                if let Some(stripped) = s.strip_suffix(suffix) {
                    s = stripped.trim().to_string();
                }
            }
            if s == before {
                break;
            }
        }
    }
    let lower = s.to_lowercase();
    if s.is_empty()
        || lower == "new chat"
        || PLATFORMS
            .iter()
            .any(|platform| platform.title_token == Some(lower.as_str()))
    {
        return match kind {
            AlertKind::NeedsAttention
            | AlertKind::TaskReview
            | AlertKind::TaskFailed
            | AlertKind::CiFailed
            | AlertKind::PrUpdate => {
                rust_i18n::t!("notif.body.fallback_attention", locale = locale).to_string()
            }
            AlertKind::ZipReady | AlertKind::DropInboxZip | AlertKind::CiSucceeded => {
                rust_i18n::t!("notif.body.fallback_completed", locale = locale).to_string()
            }
            AlertKind::TurnComplete => {
                rust_i18n::t!("notif.body.fallback_idle", locale = locale).to_string()
            }
        };
    }
    truncate_body(&s, locale)
}

/// M112 T2: the per-locale truncation rule — cut on a char boundary with
/// an ellipsis at the catalog-declared budget
/// (`notif.body.max_chars`, falling back to the historical 110).
fn truncate_body(s: &str, locale: &str) -> String {
    let limit = crate::locale::body_truncation_limit_for(locale);
    if s.chars().count() > limit {
        let cut: String = s.chars().take(limit.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    } else {
        s.to_string()
    }
}

/// M112 T3: the interruption level by kind. Kinds that demand a human
/// (a captcha/confirmation waiting, a failed task, a failing CI run) are
/// time-sensitive and may break through Focus; the informational
/// deliverable/turn kinds are passive (history only — they never light up
/// the screen); the interactive review kinds keep a plain active banner.
#[must_use]
pub fn interruption_for(kind: AlertKind) -> InterruptionLevel {
    match kind {
        AlertKind::NeedsAttention | AlertKind::TaskFailed | AlertKind::CiFailed => {
            InterruptionLevel::TimeSensitive
        }
        AlertKind::TaskReview | AlertKind::PrUpdate => InterruptionLevel::Active,
        AlertKind::ZipReady
        | AlertKind::DropInboxZip
        | AlertKind::TurnComplete
        | AlertKind::CiSucceeded => InterruptionLevel::Passive,
    }
}

/// M112 T1/A2: the notification thread identifier. A payload carrying the
/// stable session id (M72) threads per session — notifications for the
/// same session stack in one thread (A2); payloads predating the field
/// keep the repo-scoped thread the pre-M112 app rendered.
#[must_use]
pub fn thread_identifier(payload: &NotificationPayload) -> String {
    match payload.session_id.as_deref() {
        Some(session_id) if !session_id.is_empty() => format!("cb-session-{session_id}"),
        _ => format!("cb-repo-{}", payload.repo_name),
    }
}

/// M112 T1: renders the localized copy once and stamps it onto the payload
/// (`rendered`), so the app channel and the one-shot argv transport carry
/// byte-identical copy — the daemon decides locale, cleanup and truncation
/// in exactly one place ("many front-ends, one brain").
///
/// M115 T2 (`docs/milestones/M115.md`): the same stamp carries the
/// Notification Center summary argument — the localized kind label the
/// grouped stack renders under the session thread (T2: "Notification
/// Center summary grouping"), decided in the same place so every transport
/// serves identical grouping text.
#[must_use]
pub fn stamp_rendered_copy(mut payload: NotificationPayload) -> NotificationPayload {
    let locale = {
        init_system_locale();
        rust_i18n::locale()
    };
    let (title, subtitle, body) = render_notification_copy_in(&payload, &locale);
    payload.rendered = Some(RenderedCopy {
        title,
        subtitle,
        body,
    });
    payload.summary_argument = Some(alert_kind_label(payload.kind, &locale));
    payload
}

/// The snooze presets the plan pins (M113 T2: "Snooze (10 min/1 h/
/// tomorrow)") — the model enum both the payload actions and the
/// `repo.snooze` params share. Re-exported here so notification consumers
/// resolve it alongside the other notify types.
pub use braid_model::snooze::SnoozePreset;

/// M113 T1: one notification action — the plan's vocabulary (Focus, Mute,
/// Snooze, Open diff, Apply artifact, Open PR) as a wire enum. The
/// risky/duration-bearing variants carry their resolved arguments so the
/// handler on click serves exactly what the stamped label promised (A2):
/// a mute button never arms a different window than its label shows.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum NotificationAction {
    /// Raise the alert's tab (the pre-M113 default click).
    Focus,
    /// Mute the alert's repository for the carried duration (custom mute
    /// durations, T2 — the label humanizes exactly this value).
    Mute {
        /// The resolved mute window in milliseconds (always > 0).
        duration_ms: u64,
    },
    /// Snooze the alert's repository until the preset's bound.
    Snooze {
        /// The snooze preset (T2's 10 min/1 h/tomorrow vocabulary).
        preset: SnoozePreset,
    },
    /// Open the alert's branch diff (the review surface for the
    /// coding-agent kinds).
    OpenDiff,
    /// Open the pull request the alert deep-links to.
    OpenPr {
        /// The https PR/review URL carried by the alert payload.
        url: String,
    },
    /// Open the workflow run/check page the CI alerts deep-link to
    /// (M75/M81 vocabulary — "Open run").
    OpenRun {
        /// The https run/check URL carried by the alert payload.
        url: String,
    },
    /// Apply the carried artifact into an isolated worktree — the risky
    /// action (T1): the app routes it through the confirmed
    /// `artifact.apply` flow (dry-run preview, then explicit confirm),
    /// never straight to a write.
    ApplyArtifact {
        /// The artifact identity the M132 capture ledger published.
        artifact_id: String,
    },
}

/// M113 T1: the stamped view of one action — the semantic action plus the
/// daemon-rendered localized label (A2: the label humanizes the exact
/// duration/id the action carries, rendered once like the M112 copy).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotificationActionView {
    /// The semantic action (flattened: `{"action": "mute", …}` on the wire).
    #[serde(flatten)]
    pub action: NotificationAction,
    /// The rendered localized button label.
    pub label: String,
}

impl NotificationAction {
    /// The macOS `UNNotificationAction` identifier this action renders as.
    /// Stable wire contracts: the app categories, the one-shot delegate
    /// and the TS clients key on these strings.
    #[must_use]
    pub fn identifier(&self) -> &'static str {
        match self {
            Self::Focus => "cb-focus",
            Self::Mute { .. } => "cb-mute",
            Self::Snooze {
                preset: SnoozePreset::TenMinutes,
            } => "cb-snooze-10m",
            Self::Snooze {
                preset: SnoozePreset::OneHour,
            } => "cb-snooze-1h",
            Self::Snooze {
                preset: SnoozePreset::Tomorrow,
            } => "cb-snooze-tomorrow",
            Self::OpenDiff => "cb-open-diff",
            Self::OpenPr { .. } => "cb-open-pr",
            Self::OpenRun { .. } => "cb-open-run",
            Self::ApplyArtifact { .. } => "cb-apply-artifact",
        }
    }

    /// The https deep link the action opens, when it is a URL-opening
    /// action. `None` for the non-URL actions.
    #[must_use]
    pub fn carried_url(&self) -> Option<&str> {
        match self {
            Self::OpenPr { url } | Self::OpenRun { url } => Some(url),
            _ => None,
        }
    }
}

/// The macOS `UNNotificationAction` identifier for one action — the free
/// function the platform layer and tests resolve (the [`NotificationAction::
/// identifier`] method's public seam, the `interruption_for` style).
#[must_use]
pub fn action_identifier(action: &NotificationAction) -> &'static str {
    action.identifier()
}

/// INV-11 (untrusted content is data): the URL-opening actions only ever
/// open https deep links — the same constraint the `open_url` action spec
/// pins — so a hostile page title/url cannot aim local schemes, files or
/// script URLs at the user's browser.
#[must_use]
pub fn guarded_https_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") || rest.is_empty() {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    if host.is_empty() {
        return None;
    }
    Some(trimmed.to_string())
}

/// M113 T1: the per-kind action set — the plan's "action sets per
/// notification kind". At most three custom buttons per banner; the
/// zip-bearing kinds offer `ApplyArtifact` only when the M132 capture
/// ledger actually published an id for the alerting session (INV-15: a
/// button that cannot resolve is never offered). `mute_duration_ms` is
/// the configured default window (`notifications.mute_duration_ms`), and
/// `artifact_id` the resolved ledger id (`None`/empty when none matched).
#[must_use]
pub fn notification_actions(
    kind: AlertKind,
    mute_duration_ms: u64,
    artifact_id: Option<&str>,
) -> Vec<NotificationAction> {
    let focus = || NotificationAction::Focus;
    let snooze = |preset| NotificationAction::Snooze { preset };
    let mute = || NotificationAction::Mute {
        duration_ms: u64::max(mute_duration_ms, 1),
    };
    let artifact = artifact_id.filter(|id| !id.trim().is_empty()).map(|id| {
        NotificationAction::ApplyArtifact {
            artifact_id: id.to_string(),
        }
    });
    match kind {
        AlertKind::NeedsAttention => vec![
            focus(),
            snooze(SnoozePreset::TenMinutes),
            snooze(SnoozePreset::OneHour),
        ],
        // The deliverable kinds are the noisy informational surface: the
        // configured mute window rides them (A2 — the label humanizes the
        // exact configured duration, never a hard-coded "30m").
        AlertKind::ZipReady | AlertKind::DropInboxZip => {
            let mut actions = Vec::with_capacity(3);
            if let Some(apply) = artifact {
                actions.push(apply);
            }
            actions.push(mute());
            actions.push(focus());
            actions
        }
        AlertKind::TurnComplete => vec![focus(), snooze(SnoozePreset::TenMinutes), mute()],
        AlertKind::TaskReview => vec![
            NotificationAction::OpenDiff,
            NotificationAction::OpenPr { url: String::new() },
            focus(),
        ],
        AlertKind::TaskFailed => vec![focus(), NotificationAction::OpenDiff],
        AlertKind::CiFailed => vec![focus(), NotificationAction::OpenRun { url: String::new() }],
        AlertKind::CiSucceeded => vec![NotificationAction::OpenRun { url: String::new() }, focus()],
        AlertKind::PrUpdate => vec![NotificationAction::OpenPr { url: String::new() }, focus()],
    }
}

/// The daemon-facing resolution: the preset against the process's system
/// timezone — the same rule [`snooze_until_ms`] pins, with the local zone
/// the daemon runs under (macOS: the user's zone; the Linux CI: UTC).
#[must_use]
pub fn snooze_until_system(preset: SnoozePreset, now_ms: u64) -> u64 {
    snooze_until_ms(preset, now_ms, &jiff::tz::TimeZone::system())
}

/// M113 T2: resolves a snooze preset to the absolute `until_ms` bound.
/// The fixed presets are plain arithmetic; `Tomorrow` is the next calendar
/// day's 09:00 in `tz` (the wake-morning rule — always the NEXT day, so a
/// 03:00 stamp still lands past the coming morning). A missing tzdb
/// degrades to UTC (deterministic and honest: the bound is documented).
#[must_use]
pub fn snooze_until_ms(preset: SnoozePreset, now_ms: u64, tz: &jiff::tz::TimeZone) -> u64 {
    const MINUTE_MS: u64 = 60_000;
    const HOUR_MS: u64 = 3_600_000;
    match preset {
        SnoozePreset::TenMinutes => now_ms.saturating_add(10 * MINUTE_MS),
        SnoozePreset::OneHour => now_ms.saturating_add(HOUR_MS),
        SnoozePreset::Tomorrow => tomorrow_nine_am_ms(now_ms, tz),
    }
}

/// The `Tomorrow` arithmetic: the next calendar day's 09:00 in `tz`, as
/// epoch milliseconds. Falls back to `now + 24 h` when the timestamp
/// cannot be resolved (never panics — a snooze button cannot crash the
/// daemon; the fallback keeps the bounded-window contract).
fn tomorrow_nine_am_ms(now_ms: u64, tz: &jiff::tz::TimeZone) -> u64 {
    const HOUR_MS: u64 = 3_600_000;
    let fallback = || now_ms.saturating_add(24 * HOUR_MS);
    let Ok(timestamp) =
        jiff::Timestamp::from_millisecond(i64::try_from(now_ms).unwrap_or(i64::MAX))
    else {
        return fallback();
    };
    let zoned = timestamp.to_zoned_datetime(tz.clone());
    let Ok(next_day) = zoned.date().tomorrow() else {
        return fallback();
    };
    // The builder keeps wall-clock semantics: the 09:00 of the next local
    // day, whatever the offset shift between the two days.
    let Ok(at_nine) = zoned
        .with()
        .date(next_day)
        .time(jiff::civil::time(9, 0, 0, 0))
        .build()
    else {
        return fallback();
    };
    u64::try_from(at_nine.timestamp().as_millisecond()).unwrap_or_else(|_| fallback())
}

/// M113 T2/A2: humanizes a duration for an action label — minutes under
/// the hour, hours from it — with the locale's plural rule (INV-07: the
/// form follows the catalog, never a hard-coded English string).
#[must_use]
pub fn humanize_duration(locale: &str, duration_ms: u64) -> String {
    const MINUTE_MS: u64 = 60_000;
    const HOUR_MS: u64 = 3_600_000;
    if duration_ms >= HOUR_MS {
        let hours = u64::max(duration_ms / HOUR_MS, 1);
        let key = crate::locale::plural_key("notif.duration.hour", locale, hours);
        return rust_i18n::t!(key, locale = locale, count = hours).to_string();
    }
    let minutes = u64::max(duration_ms / MINUTE_MS, 1);
    let key = crate::locale::plural_key("notif.duration.min", locale, minutes);
    rust_i18n::t!(key, locale = locale, count = minutes).to_string()
}

/// M113 T2: renders the localized button label for one action (A2 — the
/// label reflects the actual configured durations because the action
/// itself carries the resolved value; the mute label humanizes exactly
/// that window, the snooze labels its pinned preset).
#[must_use]
pub fn render_action_label(action: &NotificationAction, locale: &str) -> String {
    match action {
        NotificationAction::Focus => {
            rust_i18n::t!("notif.action.focus_tab", locale = locale).to_string()
        }
        NotificationAction::Mute { duration_ms } => rust_i18n::t!(
            "notif.action.mute_for",
            locale = locale,
            duration = humanize_duration(locale, *duration_ms)
        )
        .to_string(),
        NotificationAction::Snooze {
            preset: SnoozePreset::TenMinutes,
        } => rust_i18n::t!(
            "notif.action.snooze_for",
            locale = locale,
            duration = humanize_duration(locale, 600_000)
        )
        .to_string(),
        NotificationAction::Snooze {
            preset: SnoozePreset::OneHour,
        } => rust_i18n::t!(
            "notif.action.snooze_for",
            locale = locale,
            duration = humanize_duration(locale, 3_600_000)
        )
        .to_string(),
        NotificationAction::Snooze {
            preset: SnoozePreset::Tomorrow,
        } => rust_i18n::t!("notif.action.snooze_tomorrow", locale = locale).to_string(),
        NotificationAction::OpenDiff => {
            rust_i18n::t!("notif.action.open_diff", locale = locale).to_string()
        }
        NotificationAction::OpenPr { .. } => {
            rust_i18n::t!("notif.action.open_pr", locale = locale).to_string()
        }
        NotificationAction::OpenRun { .. } => {
            rust_i18n::t!("notif.action.open_run", locale = locale).to_string()
        }
        NotificationAction::ApplyArtifact { .. } => {
            rust_i18n::t!("notif.action.apply_artifact", locale = locale).to_string()
        }
    }
}

/// M113 T1/A2: resolves the per-kind action set and stamps it — with the
/// rendered labels — onto the payload (`actions`), the same
/// "render once daemon-side" seam the M112 copy uses. The deep-link
/// actions take the alert's https URL (https-guarded, INV-11); the
/// zip-bearing kinds take the resolved M132 ledger id.
#[must_use]
pub fn stamp_notification_actions(
    mut payload: NotificationPayload,
    mute_duration_ms: u64,
    artifact_id: Option<&str>,
) -> NotificationPayload {
    let locale = {
        crate::locale::init_system_locale();
        rust_i18n::locale().to_string()
    };
    let deep_link = guarded_https_url(&payload.url);
    payload.actions = notification_actions(payload.kind, mute_duration_ms, artifact_id)
        .into_iter()
        .map(|mut action| {
            // The URL-opening actions ride the alert's own deep link.
            if action.carried_url().is_some_and(str::is_empty)
                && let Some(url) = &deep_link
            {
                action = match action {
                    NotificationAction::OpenPr { .. } => {
                        NotificationAction::OpenPr { url: url.clone() }
                    }
                    NotificationAction::OpenRun { .. } => {
                        NotificationAction::OpenRun { url: url.clone() }
                    }
                    other => other,
                };
            }
            NotificationActionView {
                label: render_action_label(&action, &locale),
                action,
            }
        })
        .collect();
    payload
}

/// Renders the localized `(title, subtitle, body)` notification triple for an
/// agent alert payload. The body prefers the adapter-provided turn summary
/// when the payload carries one (the delivery tail only sets it when the
/// user opted in), falling back to the cleaned conversation title.
#[must_use]
pub fn render_notification_copy(payload: &NotificationPayload) -> (String, String, String) {
    init_system_locale();
    let locale = rust_i18n::locale();
    render_notification_copy_in(payload, &locale)
}

/// The locale-parameterized copy render ([`render_notification_copy`] is
/// the process-locale wrapper): the digest copy and the M112 locale
/// snapshot tests render under an explicit catalog locale without touching
/// the process default (INV-07: every string resolves through the catalog).
#[must_use]
pub fn render_notification_copy_in(
    payload: &NotificationPayload,
    locale: &str,
) -> (String, String, String) {
    let title = if payload.repo_name.trim().is_empty() {
        "ContextBraid".to_string()
    } else {
        payload.repo_name.trim().to_string()
    };
    let status_text = alert_kind_label(payload.kind, locale);
    let subtitle = if payload.kind == AlertKind::DropInboxZip {
        rust_i18n::t!(
            "notif.subtitle.drop_inbox",
            locale = locale,
            status = status_text
        )
        .to_string()
    } else {
        let browser_label = format_browser_label(&payload.browser);
        if let Some(platform) = detect_platform_label(&payload.url) {
            rust_i18n::t!(
                "notif.subtitle.agent_with_platform",
                locale = locale,
                platform = platform,
                browser = browser_label,
                status = status_text
            )
            .to_string()
        } else {
            rust_i18n::t!(
                "notif.subtitle.agent_browser_only",
                locale = locale,
                browser = browser_label,
                status = status_text
            )
            .to_string()
        }
    };
    let body = match payload.summary.as_deref() {
        Some(summary) if !summary.trim().is_empty() => truncate_body(summary.trim(), locale),
        _ => clean_notification_body(&payload.raw_title, payload.kind, &payload.url, locale),
    };
    (title, subtitle, body)
}

/// The M111 T2 one-shot helper launch plan: the program and argv a platform
/// executor spawns to post one agent alert when no app connection is
/// subscribed (`docs/milestones/M111.md` T1/T2). The plan is a pure value so
/// the portable tests pin its shape — the pre-M111 transport it replaces was
/// a long-lived accessory process listening on a run-dir socket behind a
/// flock lock, waking ~2×/s to poll for connections; the one-shot launches,
/// posts and exits, so no process wakes periodically for notifications
/// (A1) and the socket, lock and poll loop are gone (T2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLaunchPlan {
    /// The program to spawn (`open` on macOS).
    pub program: String,
    /// The argv after the program (`-g -a <bundle> --args notify-agent <json>`).
    pub args: Vec<String>,
}

/// The bundle locations the fallback one-shot searches, in order: the M20
/// installer's Application Support drop first, then the `/Applications`
/// copy a user may have dragged there. The notification identity (bundle
/// id, icon — T4) rides the bundle, so delivery degrades honestly when
/// neither exists (the M111 doctor check surfaces the state).
#[must_use]
pub fn app_bundle_candidates() -> Vec<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join("Library/Application Support/ContextBraid/ContextBraid.app"));
    }
    candidates.push(std::path::PathBuf::from("/Applications/ContextBraid.app"));
    candidates
}

/// Builds the one-shot launch plan for an installed bundle: `open -g` (no
/// activation — the `LSUIElement` accessory app), `--args notify-agent <json>` so
/// the app's argv route posts the alert and exits. The payload rides argv
/// verbatim — the same JSON line the push pump's `notify.deliver` event
/// carries, one parse shape for both transports.
#[must_use]
pub fn one_shot_launch_plan(bundle: &std::path::Path, payload_json: &str) -> AgentLaunchPlan {
    AgentLaunchPlan {
        program: "/usr/bin/open".to_string(),
        args: vec![
            "-g".to_string(),
            "-a".to_string(),
            bundle.to_string_lossy().into_owned(),
            "--args".to_string(),
            "notify-agent".to_string(),
            payload_json.to_string(),
        ],
    }
}

/// Resolves the delivery plan for one alert: the first installed bundle's
/// one-shot launch, or `None` when no bundle is installed (the caller
/// logs; the M111 doctor check tells the user how to restore delivery).
#[must_use]
pub fn agent_alert_plan(payload_json: &str) -> Option<AgentLaunchPlan> {
    agent_alert_plan_with(&app_bundle_candidates(), payload_json)
}

/// The candidate-list seam of [`agent_alert_plan`] (the unit test checks
/// the honest `None` verdict against a list that cannot exist on any host).
fn agent_alert_plan_with(
    candidates: &[std::path::PathBuf],
    payload_json: &str,
) -> Option<AgentLaunchPlan> {
    candidates
        .iter()
        .find(|bundle| bundle.exists())
        .map(|bundle| one_shot_launch_plan(bundle, payload_json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_notification_i18n_renders_real_copy() {
        let p = NotificationPayload {
            repo_name: "glyim".to_string(),
            browser: "brave".to_string(),
            window_id: 1,
            tab_id: 2,
            url: "https://z.ai".to_string(),
            kind: AlertKind::TurnComplete,
            raw_title: "Glyim".to_string(),
            ..NotificationPayload::default()
        };
        let (title, subtitle, body) = render_notification_copy(&p);
        assert_eq!(title, "glyim");
        assert!(!subtitle.contains("notif."), "raw key leaked: {subtitle}");
        assert!(
            subtitle.contains("Z.ai") && subtitle.contains("Brave"),
            "unexpected subtitle: {subtitle}"
        );
        assert_eq!(body, "Glyim");
    }

    #[test]
    fn test_platform_detection_labels_known_agent_urls() {
        let gemini_url = ["https", ":", "//", "gemini", ".google.com", "/app/abc"].join("");
        let p_gem = NotificationPayload {
            repo_name: "demo".to_string(),
            browser: "brave".to_string(),
            window_id: 1,
            tab_id: 2,
            url: gemini_url,
            kind: AlertKind::TurnComplete,
            raw_title: "Chat".to_string(),
            ..NotificationPayload::default()
        };
        let (_, sub_gem, _) = render_notification_copy(&p_gem);
        assert!(
            sub_gem.contains("Gemini"),
            "Expected Gemini in subtitle, got: {sub_gem}"
        );

        let gai_url = [
            "https",
            ":",
            "//",
            "www",
            ".google.com",
            "/search?q=rust&udm=50",
        ]
        .join("");
        let p_gai = NotificationPayload {
            url: gai_url,
            ..p_gem
        };
        let (_, sub_gai, _) = render_notification_copy(&p_gai);
        assert!(
            sub_gai.contains("Google AI"),
            "Expected Google AI in subtitle, got: {sub_gai}"
        );
    }

    /// M44 T3 (`docs/milestones/M44.md`): "Add tests for >= 15 ccTLDs and
    /// look-alike domains" — the AI Mode ccTLD matrix runs against the
    /// generated registry: every enumerated country domain classifies its
    /// `udm=50` deep link and `/ai` path as Google AI, a plain search on
    /// the same host stays unclassified, and look-alike hosts never match.
    #[test]
    fn google_ai_mode_covers_the_cctld_matrix() {
        // The google platform entry is the aiMode declaration with the
        // widest ccTLD enumeration; `unwrap_or(&[])` keeps the lint-clean
        // failure mode (the size assert below reports the real problem).
        let hosts: &[&str] = PLATFORMS
            .iter()
            .filter_map(|entry| entry.ai_mode.as_ref())
            .map(|ai| ai.additional_hosts)
            .max_by_key(|hosts| hosts.len())
            .unwrap_or(&[]);
        assert!(
            hosts.len() >= 15,
            "the registry enumerates >= 15 ccTLDs, got {}",
            hosts.len()
        );
        for host in hosts {
            assert_eq!(
                detect_platform_label(&format!("https://www.{host}/search?q=x&udm=50")),
                Some("Google AI"),
                "{host} udm=50 deep link is AI Mode"
            );
            assert_eq!(
                detect_platform_label(&format!("https://www.{host}/ai/chat/abc")),
                Some("Google AI"),
                "{host} /ai path is AI Mode"
            );
            assert_eq!(
                detect_platform_label(&format!("https://www.{host}/search?q=plain")),
                None,
                "a plain {host} search is not AI Mode"
            );
        }
        for lookalike in [
            "https://google.evil.com/search?udm=50",
            "https://www.google.ca.evil.com/search?udm=50",
            "https://notgoogle.de/search?udm=50",
        ] {
            assert_eq!(
                detect_platform_label(lookalike),
                None,
                "look-alike hosts never classify: {lookalike}"
            );
        }
    }

    /// M111 T2 (`docs/milestones/M111.md`): "Remove the helper app, `/tmp`
    /// socket/lock, busy loop and the osascript path" — the fallback is a
    /// headless **one-shot**: launch with `notify-agent <json>`, post, exit.
    /// The plan carries no socket path, no lock file and no polling loop,
    /// so no process wakes periodically for notifications (A1: idle
    /// wakeups attributable to notifications = 0).
    #[test]
    fn m111_t2_fallback_plan_is_a_one_shot_launch_without_a_socket() {
        let bundle = std::path::PathBuf::from("/Applications/ContextBraid.app");
        let payload = NotificationPayload {
            repo_name: "context-braid".to_string(),
            browser: "chromium".to_string(),
            window_id: 1,
            tab_id: 7,
            url: "https://chat.example/c/abc".to_string(),
            kind: AlertKind::NeedsAttention,
            raw_title: "review ready".to_string(),
            ..NotificationPayload::default()
        };
        let json = serde_json::to_string(&payload).expect("payload serializes");
        let plan = one_shot_launch_plan(&bundle, &json);
        assert_eq!(plan.program, "/usr/bin/open");
        assert_eq!(
            plan.args,
            vec![
                "-g".to_string(),
                "-a".to_string(),
                "/Applications/ContextBraid.app".to_string(),
                "--args".to_string(),
                "notify-agent".to_string(),
                json.clone(),
            ],
            "one-shot argv: launch -g, app bundle, notify-agent route, payload argv"
        );
        assert!(
            !json.contains("braid-notify-app.sock"),
            "no helper socket anywhere in the delivery shape"
        );
        // The argv payload is the same JSON the notify.deliver push carries:
        // one parse shape for both transports.
        let round: NotificationPayload = serde_json::from_str(&json).expect("argv payload parses");
        assert_eq!(round, payload);
    }

    /// M111 T2: the bundle search order — the M20 installer's Application
    /// Support drop first, `/Applications` second — and `agent_alert_plan`
    /// answers the first installed bundle. With no bundle installed the
    /// delivery degrades honestly (`None`), never through the osascript
    /// path the milestone removes.
    #[test]
    fn m111_t2_bundle_candidates_search_installer_path_then_applications() {
        let candidates = app_bundle_candidates();
        let names: Vec<String> = candidates
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 2, "exactly the two documented locations");
        assert!(
            names[0].ends_with("Library/Application Support/ContextBraid/ContextBraid.app"),
            "the M20 installer path comes first: {}",
            names[0]
        );
        assert_eq!(
            names[1], "/Applications/ContextBraid.app",
            "the dragged copy is the second candidate"
        );
        // No bundle exists in the test sandbox: the plan resolves to None
        // (the doctor check surfaces the degraded state to the user).
        let absent = [std::path::PathBuf::from(
            "/nonexistent-contextbraid-tests/ContextBraid.app",
        )];
        assert!(
            agent_alert_plan_with(&absent, "{}").is_none(),
            "no bundle installed → honest None, no osascript fallback"
        );
    }
}
