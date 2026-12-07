//! The platform registry glue (M35, `docs/milestones/M35.md`): the
//! hand-written companion of the generated tables
//! ([`platform_registry.gen.rs`], produced by `cargo run -p xtask --
//! registry` from `registry/*.yaml`).
//!
//! One registry file defines every supported platform/browser/editor/terminal
//! identity (M35 goal) and is compiled into Rust, TS, the WXT manifest and
//! the README/store lists (T2); the detectors consume lookups, never
//! hard-coded tables (T3, A3).

#[path = "platform_registry.gen.rs"]
mod generated;

pub use generated::{
    AiModeEntry, BROWSERS, BrowserEntry, EDITORS, EditorEntry, PLATFORMS, PlatformEntry,
    ProjectDiscoveryEntry, TERMINALS, TerminalEntry,
};

/// The platform whose host matches `host` (suffix semantics, H-044), or
/// `None`. `ai_mode` platforms match through their additional hosts as well
/// (the ccTLD variants of Google AI Mode).
#[must_use]
pub fn platform_for_host(host: &str) -> Option<&'static PlatformEntry> {
    let host = host.to_lowercase();
    PLATFORMS.iter().find(|platform| {
        platform
            .hosts
            .iter()
            .chain(
                platform
                    .ai_mode
                    .iter()
                    .flat_map(|ai| ai.additional_hosts.iter()),
            )
            .any(|domain| host_matches_domain(&host, domain))
    })
}

/// H-044 exact-host semantics: `host == domain` or `host` is a direct
/// subdomain — a shared substring never matches.
#[must_use]
pub fn host_matches_domain(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
}

/// The default editor (the single registry entry flagged `default`), used as
/// the fallback for unknown `editor.favorite` values.
#[must_use]
pub fn default_editor() -> &'static EditorEntry {
    EDITORS
        .iter()
        .find(|editor| editor.is_default)
        .unwrap_or(&EDITORS[0])
}

/// The M63 open-project discovery recipe for editor `id`, or `None` when the
/// editor carries none (the VS Code family rides its M62 `storage.json`
/// seam instead). Lookups compare the stable registry id — favorites resolve
/// to their id through [`crate::editor::resolve_editor_spec`] first.
#[must_use]
pub fn editor_project_discovery(id: &str) -> Option<&'static ProjectDiscoveryEntry> {
    EDITORS
        .iter()
        .find(|editor| editor.id == id)
        .and_then(|editor| editor.project_discovery.as_ref())
}

/// The macOS bundle identifier registered for `browser`, or `None` when the
/// entry carries no verified bundle id yet (M46 T3: `activate_browser_app`
/// resolves through this lookup instead of a hard-coded match arm).
#[must_use]
pub fn browser_bundle_id(browser: &str) -> Option<&'static str> {
    BROWSERS
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(browser))
        .and_then(|entry| entry.bundle_id)
}

/// The registry browser matching the reported brand list (`navigator.
/// userAgentData.brands`, M46 T1) or, as the fallback, the user-agent token.
///
/// Match order: a specific fork brand (`Microsoft Edge`, `Brave`, ...) wins
/// over the generic `Chromium` platform brand every Chromium browser
/// reports, then UA tokens decide (Edge is UA-identifiable through `Edg/`
/// even when the brand list is unavailable). `false`-positive brand strings
/// (`Not_A Brand` & friends) never match — the lookup compares against the
/// registry's exact brand names. Returns `None` when no identity claims the
/// evidence (the caller falls back to the build target, e.g. `firefox`).
#[must_use]
pub fn browser_for_ua(ua: &str, brands: &[&str]) -> Option<&'static BrowserEntry> {
    let entry_for_brand = |brand: &str| {
        BROWSERS
            .iter()
            .find(|entry| entry.ua_brands.contains(&brand))
    };
    // Pass 1: specific fork brands (the shared `Chromium` base brand only
    // matches when nothing more specific claims the tab — pass 3).
    if let Some(brand) = brands
        .iter()
        .filter(|brand| !brand.eq_ignore_ascii_case("Chromium"))
        .find(|brand| entry_for_brand(brand).is_some())
    {
        return entry_for_brand(brand);
    }
    // Pass 2: UA tokens (forks whose brand list is unavailable).
    if let Some(entry) = BROWSERS.iter().find(|entry| {
        entry
            .ua_token
            .is_some_and(|token| !token.is_empty() && ua.contains(token))
    }) {
        return Some(entry);
    }
    // Pass 3: the generic Chromium base brand.
    brands.iter().find_map(|brand| {
        if brand.eq_ignore_ascii_case("Chromium") {
            BROWSERS.iter().find(|entry| entry.id == "chromium")
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{
        browser_bundle_id, browser_for_ua, default_editor, host_matches_domain, platform_for_host,
    };

    /// M35 A2: look-alike hosts never classify.
    #[test]
    fn host_matching_is_exact_domain() {
        assert!(host_matches_domain("chat.z.ai", "z.ai"));
        assert!(host_matches_domain("z.ai", "z.ai"));
        assert!(!host_matches_domain("buzz.ai", "z.ai"));
        assert!(!host_matches_domain("z.ai.evil.com", "z.ai"));
        assert!(!host_matches_domain("notz.ai", "z.ai"));
    }

    /// Registry lookups back the detectors (T3).
    #[test]
    fn platform_lookup_covers_the_registry() {
        assert_eq!(
            platform_for_host("chat.z.ai").map(|entry| entry.id),
            Some("zai")
        );
        assert_eq!(
            platform_for_host("www.google.com").map(|entry| entry.id),
            Some("google")
        );
        assert_eq!(platform_for_host("buzz.ai").map(|entry| entry.id), None);
    }

    /// Exactly one default editor exists and the lookup finds it.
    #[test]
    fn default_editor_is_registry_driven() {
        assert_eq!(default_editor().id, "zed");
    }

    /// M46 T3/A2 (`docs/milestones/M46.md`): "Arc/Vivaldi/Opera tabs are
    /// labelled and focused correctly" — activation bundle ids resolve
    /// through the registry; channels are first-class focus targets.
    #[test]
    fn browser_bundle_ids_resolve_through_the_registry() {
        assert_eq!(browser_bundle_id("arc"), Some("company.thebrowser.Browser"));
        assert_eq!(browser_bundle_id("vivaldi"), Some("com.vivaldi.Vivaldi"));
        assert_eq!(browser_bundle_id("opera"), Some("com.operasoftware.Opera"));
        assert_eq!(browser_bundle_id("chrome"), Some("com.google.Chrome"));
        assert_eq!(browser_bundle_id("brave"), Some("com.brave.Browser"));
        assert_eq!(browser_bundle_id("edge"), Some("com.microsoft.edgemac"));
        assert_eq!(browser_bundle_id("firefox"), Some("org.mozilla.firefox"));
        assert_eq!(
            browser_bundle_id("chrome-canary"),
            Some("com.google.Chrome.canary")
        );
        assert_eq!(
            browser_bundle_id("zen"),
            None,
            "labelling-only until verified"
        );
        assert_eq!(browser_bundle_id("not-a-browser"), None);
    }

    /// M46 T1: brand evidence wins over UA tokens; look-alike brand strings
    /// never classify; a UA token identifies a fork exactly; no evidence at
    /// all falls back to `None` (the caller uses the build target).
    #[test]
    fn browser_ua_detection_matches_brands_then_tokens() {
        let chrome_brands = ["Not_A Brand", "Google Chrome", "Chromium"];
        assert_eq!(
            browser_for_ua("Mozilla/5.0 Chrome/120", &chrome_brands).map(|entry| entry.id),
            Some("chrome")
        );
        let brave_brands = ["Not:A-Brand", "Brave", "Chromium"];
        assert_eq!(
            browser_for_ua("anything", &brave_brands).map(|entry| entry.id),
            Some("brave")
        );
        assert_eq!(
            browser_for_ua(
                "Mozilla/5.0 (Macintosh) AppleWebKit/537.36 Chrome/120 Safari/537.36 Edg/120",
                &["Not_A Brand", "Chromium"],
            )
            .map(|entry| entry.id),
            Some("edge")
        );
        assert_eq!(
            browser_for_ua("Mozilla/5.0 Vivaldi/6.0", &[]).map(|entry| entry.id),
            Some("vivaldi")
        );
        assert_eq!(
            browser_for_ua("Mozilla/5.0 OPR/60.0", &[]).map(|entry| entry.id),
            Some("opera")
        );
        assert!(
            browser_for_ua("Mozilla/5.0 Chrome/120", &[]).is_none(),
            "no claimable evidence ⇒ the caller falls back to the build target"
        );
    }
}
