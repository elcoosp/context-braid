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
    AiModeEntry, BROWSERS, BrowserEntry, EDITORS, EditorEntry, PLATFORMS, PlatformEntry, TERMINALS,
    TerminalEntry,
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

#[cfg(test)]
mod tests {
    use super::{default_editor, host_matches_domain, platform_for_host};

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
}
