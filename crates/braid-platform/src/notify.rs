//! Localized notification copy: platform detection and body cleanup for agent
//! alerts (INV-07 — no hard-coded language in user-visible strings).

use crate::locale::init_system_locale;
use crate::platform_registry::{PLATFORMS, host_matches_domain};

/// The alert categories the daemon can raise for a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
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

/// Everything the notification pipeline needs to render and deliver an alert.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotificationPayload {
    pub repo_name: String,
    pub browser: String,
    pub window_id: i64,
    pub tab_id: i64,
    pub url: String,
    pub kind: AlertKind,
    pub raw_title: String,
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
                    return Some(entry.display_name);
                }
            }
            None => return Some(entry.display_name),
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

fn clean_notification_body(raw_title: &str, kind: AlertKind) -> String {
    let mut s = raw_title.trim().to_string();
    for suffix in [
        " - Google Search",
        " - Recherche Google",
        " - Z.ai",
        " - Qwen",
        " - Gemini",
        " - DeepSeek",
        " | Z.ai",
        " | Qwen",
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_string();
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
            | AlertKind::PrUpdate => rust_i18n::t!("notif.body.fallback_attention").to_string(),
            AlertKind::ZipReady | AlertKind::DropInboxZip | AlertKind::CiSucceeded => {
                rust_i18n::t!("notif.body.fallback_completed").to_string()
            }
            AlertKind::TurnComplete => rust_i18n::t!("notif.body.fallback_idle").to_string(),
        };
    }
    if s.chars().count() > 110 {
        let cut: String = s.chars().take(109).collect();
        format!("{}…", cut.trim_end())
    } else {
        s
    }
}

/// Renders the localized `(title, subtitle, body)` notification triple for an
/// agent alert payload.
#[must_use]
pub fn render_notification_copy(payload: &NotificationPayload) -> (String, String, String) {
    init_system_locale();
    let title = if payload.repo_name.trim().is_empty() {
        "ContextBraid".to_string()
    } else {
        payload.repo_name.trim().to_string()
    };
    let status_text = match payload.kind {
        AlertKind::NeedsAttention => rust_i18n::t!("notif.status.needs_attention").to_string(),
        AlertKind::ZipReady => rust_i18n::t!("notif.status.zip_ready").to_string(),
        AlertKind::TurnComplete => rust_i18n::t!("notif.status.turn_complete").to_string(),
        AlertKind::DropInboxZip => rust_i18n::t!("notif.status.drop_inbox_zip").to_string(),
        AlertKind::TaskReview => rust_i18n::t!("notif.status.task_review").to_string(),
        AlertKind::TaskFailed => rust_i18n::t!("notif.status.task_failed").to_string(),
        AlertKind::CiFailed => rust_i18n::t!("notif.status.ci_failed").to_string(),
        AlertKind::CiSucceeded => rust_i18n::t!("notif.status.ci_succeeded").to_string(),
        AlertKind::PrUpdate => rust_i18n::t!("notif.status.pr_update").to_string(),
    };
    let subtitle = if payload.kind == AlertKind::DropInboxZip {
        rust_i18n::t!("notif.subtitle.drop_inbox", status = status_text).to_string()
    } else {
        let browser_label = format_browser_label(&payload.browser);
        if let Some(platform) = detect_platform_label(&payload.url) {
            rust_i18n::t!(
                "notif.subtitle.agent_with_platform",
                platform = platform,
                browser = browser_label,
                status = status_text
            )
            .to_string()
        } else {
            rust_i18n::t!(
                "notif.subtitle.agent_browser_only",
                browser = browser_label,
                status = status_text
            )
            .to_string()
        }
    };
    (
        title,
        subtitle,
        clean_notification_body(&payload.raw_title, payload.kind),
    )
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
    app_bundle_candidates()
        .into_iter()
        .find(|bundle| bundle.exists())
        .map(|bundle| one_shot_launch_plan(&bundle, payload_json))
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
        assert!(
            agent_alert_plan("{}").is_none(),
            "no bundle installed → honest None, no osascript fallback"
        );
    }
}
