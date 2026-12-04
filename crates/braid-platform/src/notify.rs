//! Localized notification copy: platform detection and body cleanup for agent
//! alerts (INV-07 — no hard-coded language in user-visible strings).

use crate::locale::init_system_locale;

/// The alert categories the daemon can raise for a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    NeedsAttention,
    ZipReady,
    TurnComplete,
    DropInboxZip,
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

/// M0 H-044: exact-host matching for agent platform labels. A host matches
/// when it equals the base domain or is a subdomain of it, so `z.ai.evil.com`
/// and `buzz.ai` never match; Google AI Mode covers the ccTLD variants and the
/// `udm=50` deep link instead of the old substring probe.
const GOOGLE_AI_HOSTS: [&str; 9] = [
    "google.com",
    "google.ca",
    "google.co.uk",
    "google.com.au",
    "google.de",
    "google.es",
    "google.fr",
    "google.it",
    "google.pt",
];

const AGENT_TABLE: &[(&str, &str)] = &[
    ("z.ai", "Z.ai"),
    ("qwen.ai", "Qwen"),
    ("gemini.google.com", "Gemini"),
    ("deepseek.com", "DeepSeek"),
];

fn detect_platform_label(url: &str) -> Option<&'static str> {
    let host = url_host(url)?;
    let path = url_path(url);
    for (domain, label) in AGENT_TABLE {
        if host_matches_domain(&host, domain) {
            return Some(label);
        }
    }
    // Google AI Mode: AI-Mode paths on Google hosts, or the `udm=50` search
    // deep link (H-044: one shared table, exact-host matching).
    if GOOGLE_AI_HOSTS
        .iter()
        .any(|domain| host_matches_domain(&host, domain))
        && (path.starts_with("/ai")
            || (path.starts_with("/search") && url.to_lowercase().contains("udm=50")))
    {
        return Some("Google AI");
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

/// H-044: `host == domain || host.ends_with(".{domain}")` — a direct
/// subdomain matches, an unrelated host sharing a substring never does.
fn host_matches_domain(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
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
    if s.is_empty()
        || matches!(
            s.to_lowercase().as_str(),
            "z.ai" | "qwen" | "gemini" | "deepseek" | "google" | "new chat"
        )
    {
        return match kind {
            AlertKind::NeedsAttention => rust_i18n::t!("notif.body.fallback_attention").to_string(),
            AlertKind::ZipReady | AlertKind::DropInboxZip => {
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
}
