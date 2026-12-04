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

fn detect_platform_label(url: &str) -> Option<&'static str> {
    let u = url.to_lowercase();
    if u.contains("z.ai") {
        Some("Z.ai")
    } else if u.contains("qwen.ai") {
        Some("Qwen")
    } else if u.contains(concat!("gemini", ".google.com")) {
        Some("Gemini")
    } else if u.contains("deepseek.com") {
        Some("DeepSeek")
    } else if u.contains("://google.com") || u.contains("google.fr/search") || u.contains("udm=50")
    {
        Some("Google AI")
    } else {
        None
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
