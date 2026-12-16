//! M122 — Locale wave 1 (`docs/milestones/M122.md`): locale resolution with
//! script subtags and the explicit language override.
//!
//! The failing tests encode the milestone's acceptance criteria, quoted for
//! plan-fidelity:
//!
//! > **T1.** Correct locale resolution using `Locale.preferredLanguages` and
//! > script subtags; add Traditional Chinese separately.
//! > **A2.** Language can be overridden independently of the system language.
//!
//! The "why this matters" line the zh pins guard against: "Locale detection
//! collapses every `zh*` to Simplified Chinese … so Traditional Chinese
//! users get the wrong script." The vectors below mirror
//! `scripts/i18n/check.test.mjs` (M122 block) so the Rust and JS resolvers
//! stay behaviour-identical.

use braid_platform::locale::{
    SUPPORTED_LOCALES, resolve_catalog_locale, resolve_catalog_locale_with_override,
};

#[test]
fn the_supported_list_carries_the_wave_1_locales() {
    // T2: "Add the seven new locales across app, Raycast, extension
    // `_locales`, CLI help and store listings" — the Rust catalogs surface.
    assert_eq!(SUPPORTED_LOCALES.len(), 14);
    for added in ["it", "nl", "pl", "pt-BR", "ru", "tr", "zh-TW"] {
        assert!(
            SUPPORTED_LOCALES.contains(&added),
            "missing wave-1 locale {added}"
        );
    }
}

#[test]
fn script_subtags_resolve_traditional_chinese_separately() {
    // T1: zh-Hant/zh-TW/zh-HK/zh-MO must not collapse to Simplified Chinese.
    for tag in [
        "zh-TW",
        "zh_Hant",
        "zh-Hant-TW",
        "zh-HK",
        "zh-MO",
        "zh-Hant-HK",
    ] {
        assert_eq!(resolve_catalog_locale(tag), "zh-TW", "tag {tag}");
    }
    // Simplified variants (and bare `zh`) keep the existing catalog.
    for tag in [
        "zh-Hans",
        "zh-Hans-CN",
        "zh-SG",
        "zh-MY",
        "zh",
        "zh-CN",
        "zh_CN",
    ] {
        assert_eq!(resolve_catalog_locale(tag), "zh-CN", "tag {tag}");
    }
}

#[test]
fn regional_variants_and_base_languages_resolve() {
    for (tag, expected) in [
        ("pt-BR", "pt-BR"),
        ("pt_BR", "pt-BR"),
        ("pt", "pt-BR"),
        ("pt-PT", "pt-BR"),
        ("it-IT", "it"),
        ("nl-NL", "nl"),
        ("pl-PL", "pl"),
        ("ru-RU", "ru"),
        ("tr-TR", "tr"),
        ("fr-CA", "fr"),
        ("DE", "de"),
    ] {
        assert_eq!(resolve_catalog_locale(tag), expected, "tag {tag}");
    }
}

#[test]
fn unknown_locales_fall_back_to_english() {
    assert_eq!(resolve_catalog_locale("nn-NO"), "en");
    assert_eq!(resolve_catalog_locale(""), "en");
}

#[test]
fn an_explicit_override_wins_over_the_system_locale() {
    // A2: the override is resolved through the same rules, then the system
    // tag; an unresolvable override is ignored.
    assert_eq!(resolve_catalog_locale_with_override("zh-TW", "fr"), "zh-TW");
    assert_eq!(resolve_catalog_locale_with_override("pt-BR", "de"), "pt-BR");
    assert_eq!(resolve_catalog_locale_with_override("tr", "fr"), "tr");
    assert_eq!(
        resolve_catalog_locale_with_override("xx-Invalid", "fr"),
        "fr"
    );
    assert_eq!(resolve_catalog_locale_with_override("", "fr"), "fr");
}
