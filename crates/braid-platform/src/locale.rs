//! System-locale detection feeding the rust-i18n catalogs (INV-07: user-facing
//! strings are localized).
//!
//! M122 T1 (`docs/milestones/M122.md`): resolution uses script subtags so
//! Traditional Chinese reaches the `zh-TW` catalog — the audited bug was
//! "locale detection collapses every `zh*` to Simplified Chinese, so
//! Traditional Chinese users get the wrong script". M122 A2: the language
//! can be overridden independently of the system locale via the
//! `CONTEXT_BRAID_LOCALE` environment variable.
//!
//! The rule table is mirrored in `scripts/i18n/lib.mjs`
//! (`resolveCatalogLocale`), `packages/raycast/src/i18n.ts` and
//! `packages/extension/src/core/ui_locale.ts`; the identical vector tables
//! in `tests/locale_resolution.rs` and the JS test suites pin all four.

use std::sync::OnceLock;

/// The catalog locales shipped under `locales/` (M122 wave 1 — 14 locales;
/// AGENTS.md §5). `sync-locales.mjs` requires every entry to appear here as
/// a literal.
pub const SUPPORTED_LOCALES: [&str; 14] = [
    "de", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW",
];

/// Resolves a raw locale tag to a catalog locale (M122 T1). Script subtags
/// decide the Chinese variant (`zh-Hant`/`zh-TW`/`zh-HK`/`zh-MO` →
/// `zh-TW`; `zh-Hans`/`zh-CN`/`zh-SG`/`zh-MY` and bare `zh` → `zh-CN`),
/// `pt` collapses to the shipped `pt-BR` variant, regional variants of a
/// supported language keep the base catalog (`fr-CA` → `fr`) and unknown
/// tags fall back to `en`.
#[must_use]
pub fn resolve_catalog_locale(tag: &str) -> &'static str {
    resolve_tagged(tag).unwrap_or("en")
}

/// M122 A2: resolution with an explicit override (the user's language
/// choice, resolved through the same rules). The override wins over the
/// system tag; an unresolvable override is ignored so a typo cannot blank
/// the UI, and an empty override means "no override".
#[must_use]
pub fn resolve_catalog_locale_with_override(override_tag: &str, tag: &str) -> &'static str {
    let chosen = override_tag.trim();
    if let Some(forced) = resolve_tagged(chosen).filter(|_| !chosen.is_empty()) {
        return forced;
    }
    resolve_catalog_locale(tag)
}

/// The rule table; `None` marks the final unknown-tag fallback.
fn resolve_tagged(tag: &str) -> Option<&'static str> {
    let norm = tag.trim().replace('_', "-").to_lowercase();
    if norm.is_empty() {
        return Some("en");
    }
    for locale in SUPPORTED_LOCALES {
        if norm == locale.to_lowercase() {
            return Some(locale);
        }
    }
    let subtags: Vec<&str> = norm.split('-').collect();
    if subtags.first() == Some(&"zh") {
        // T1: script subtags separate Traditional Chinese from Simplified.
        if subtags.contains(&"hant")
            || subtags.contains(&"tw")
            || subtags.contains(&"hk")
            || subtags.contains(&"mo")
        {
            return Some("zh-TW");
        }
        // Bare `zh` and every other region/script keep the Simplified catalog.
        return Some("zh-CN");
    }
    if subtags.first() == Some(&"pt") {
        return Some("pt-BR");
    }
    if let Some(base) = subtags.first() {
        // Base-language match; the `zh`/`pt` bases never reach here (handled
        // above with their variant rules).
        for locale in SUPPORTED_LOCALES {
            if locale.split('-').next() == Some(*base) {
                return Some(locale);
            }
        }
    }
    None
}

/// Initializes the localized-string locale from the `CONTEXT_BRAID_LOCALE`
/// override and the operating system once per process (falls back to `en`
/// for unknown locales).
pub fn init_system_locale() {
    static LOCALE: OnceLock<&'static str> = OnceLock::new();
    let chosen = *LOCALE.get_or_init(|| {
        let override_tag = std::env::var("CONTEXT_BRAID_LOCALE").unwrap_or_default();
        let raw = sys_locale::get_locale().unwrap_or_else(|| "en".to_string());
        resolve_catalog_locale_with_override(&override_tag, &raw)
    });
    rust_i18n::set_locale(chosen);
}
