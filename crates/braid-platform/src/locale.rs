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

/// The CLDR-style cardinal plural form a locale renders `count` with
/// (M112 T1: "localized templates with plurals" — `docs/milestones/M112.md`).
/// Catalog keys carry the form as a suffix (`key_one`, `key_few`, `key_many`,
/// `key_other`); locales whose grammar only distinguishes one/other render
/// `Other` for everything but the singular.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluralForm {
    /// The singular form (`key_one`).
    One,
    /// The paucal form — Russian/Polish 2–4 (`key_few`).
    Few,
    /// The greater-paucal form — Russian/Polish 5+ (`key_many`).
    Many,
    /// The general/plural form (`key_other`).
    Other,
}

/// The plural rule for one shipped catalog locale: the languages whose
/// grammars distinguish more than one/non-one (ru, pl) get the CLDR
/// one/few/many split; `fr` counts zero as singular (CLDR `fr`); the
/// CJK locales never inflect (`Other`); the remaining Romance/Germanic
/// locales use the plain one/other split.
#[must_use]
pub fn plural_form(locale: &str, count: u64) -> PluralForm {
    match locale {
        "ru" => {
            let n = count % 100;
            if count % 10 == 1 && n != 11 {
                PluralForm::One
            } else if (2..=4).contains(&(count % 10)) && !(12..=14).contains(&n) {
                PluralForm::Few
            } else {
                PluralForm::Many
            }
        }
        "pl" => {
            let n = count % 100;
            if count == 1 {
                PluralForm::One
            } else if (2..=4).contains(&(count % 10)) && !(12..=14).contains(&n) {
                PluralForm::Few
            } else {
                PluralForm::Many
            }
        }
        "fr" if count <= 1 => PluralForm::One,
        "de" | "en" | "es" | "it" | "nl" | "pt-BR" | "tr" if count == 1 => PluralForm::One,
        _ => PluralForm::Other,
    }
}

/// The catalog suffix a [`PluralForm`] renders as.
#[must_use]
pub fn form_suffix(form: PluralForm) -> &'static str {
    match form {
        PluralForm::One => "one",
        PluralForm::Few => "few",
        PluralForm::Many => "many",
        PluralForm::Other => "other",
    }
}

/// Resolves the pluralized catalog key for `base` under `locale`: the form
/// suffix the locale renders `count` with, falling back through
/// `few`/`many`/`one` → `other` → the bare key so a locale missing a form
/// still renders (a raw key never leaks into user-visible copy, INV-07).
/// The caller passes the returned key to [`rust_i18n::t!`] (dynamic keys
/// are supported) with the same `locale`.
///
/// Availability is decided by `available` against **the caller's own
/// catalog**: rust-i18n embeds translations per crate, so a check written
/// in this crate can only see the platform catalog — a caller whose keys
/// live in another crate's `locales/` (the daemon's `notify.*` keys) must
/// pass its own `t!`-based check or every foreign key looks missing and
/// the bare key leaks (the audited `notify_policy` digest bug).
#[must_use]
pub fn plural_key_with_availability(
    base: &str,
    locale: &str,
    count: u64,
    available: &impl Fn(&str, &str) -> bool,
) -> String {
    let form = plural_form(locale, count);
    let candidate = format!("{base}_{}", form_suffix(form));
    if available(&candidate, locale) {
        return candidate;
    }
    if form != PluralForm::Other {
        let fallback = format!("{base}_other");
        if available(&fallback, locale) {
            return fallback;
        }
    }
    base.to_string()
}

/// Resolves the pluralized catalog key for a **platform-catalog** `base`
/// (the `notif.*` keys this crate ships): the form suffix the locale
/// renders `count` with, with the same fallback chain as
/// [`plural_key_with_availability`], checked against this crate's embedded
/// catalog. Keys living in another crate's catalog need that crate to call
/// [`plural_key_with_availability`] with its own `t!`-based check.
#[must_use]
pub fn plural_key(base: &str, locale: &str, count: u64) -> String {
    plural_key_with_availability(base, locale, count, &|key, locale| {
        key_available(key, locale)
    })
}

/// Whether a catalog key exists for `locale`: `rust_i18n::t!` echoes the
/// key back when the catalog misses it, so availability is `t!(key) != key`.
/// Locale-scoped lookups pass `locale = ...` explicitly — the caller may
/// render under a locale other than the process default (the digest copy
/// does).
fn key_available(key: &str, locale: &str) -> bool {
    rust_i18n::t!(key, locale = locale) != key
}

/// The notification-body truncation budget the current locale declares
/// (M112 T2: "truncation rules per locale" — the catalogs carry the rule as
/// `notif.body.max_chars`, so translators control the display budget; the
/// CJK catalogs spend less than the Latin budget because CJK glyphs are
/// about twice as wide). Missing/unparsable keys fall back to the
/// historical 110-character rule.
#[must_use]
pub fn body_truncation_limit() -> usize {
    let locale = rust_i18n::locale();
    body_truncation_limit_for(&locale)
}

/// The truncation budget under an explicit catalog locale (the
/// locale-parameterized copy render reads it without touching the process
/// default).
#[must_use]
pub fn body_truncation_limit_for(locale: &str) -> usize {
    let rendered = rust_i18n::t!("notif.body.max_chars", locale = locale).to_string();
    rendered.parse::<usize>().unwrap_or(110)
}
