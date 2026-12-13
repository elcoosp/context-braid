//! The M193 A1 locale/platform vector table (`docs/milestones/M193.md`
//! A1: "Fixtures for each supported platform yield correct reset
//! timestamps in multiple locales"). Each fixture pins one
//! platform × locale banner to its exact reset epoch-ms (computed
//! independently of the model's civil-day arithmetic; the observation
//! is 2026-12-13T10:30:00Z).

use braid_model::rate_limit::parse_limit_banner;

/// 2026-12-13T10:30:00Z.
const OBSERVED: u64 = 1_797_157_800_000;

/// `(platform, locale, banner, utc_offset_seconds, expected_reset_ms)`.
const FIXTURES: &[(&str, &str, &str, i64, u64)] = &[
    // en: "3:00 PM" → 15:00 UTC same day (offset 0).
    (
        "claude",
        "en",
        "You've hit your usage limit. Try again at 3:00 PM.",
        0,
        1_797_174_000_000, // 2026-12-13T15:00:00Z
    ),
    // fr: "15 h 30" at +01:00 → 14:30 UTC same day.
    (
        "chatgpt",
        "fr",
        "Limite d'utilisation atteinte. Réessayez à 15 h 30 (heure de Paris).",
        3_600,
        1_797_172_200_000, // 2026-12-13T14:30:00Z
    ),
    // de: "09:15 Uhr" at +01:00 → 08:15 UTC is *before* the observation
    // → rolls to tomorrow 08:15 UTC (the rollover rule).
    (
        "gemini",
        "de",
        "Limit erreicht. Versuche es erneut um 09:15 Uhr.",
        3_600,
        1_797_236_100_000, // 2026-12-14T08:15:00Z
    ),
    // es: "4:00 p. m." at -05:00 → 21:00 UTC same day.
    (
        "perplexity",
        "es",
        "Has alcanzado el límite. Inténtalo de nuevo a las 4:00 p. m.",
        -18_000,
        1_797_195_600_000, // 2026-12-13T21:00:00Z
    ),
    // ja: "15:00" at +09:00 → 06:00 UTC is before the observation
    // (19:30 local) → tomorrow 06:00 UTC.
    (
        "copilot",
        "ja",
        "利用制限に達しました。15:00 以降に再試行してください。",
        32_400,
        1_797_228_000_000, // 2026-12-14T06:00:00Z
    ),
    // ko: "16시 30분" at +09:00 → 07:30 UTC → tomorrow.
    (
        "claude",
        "ko",
        "사용량 한도에 도달했습니다. 16시 30분에 다시 시도하세요.",
        32_400,
        1_797_233_400_000, // 2026-12-14T07:30:00Z
    ),
    // zh-CN: "14:00" at +08:00 → 06:00 UTC → tomorrow.
    (
        "chatgpt",
        "zh-CN",
        "本月用量已达上限，请于 14:00 后重试。",
        28_800,
        1_797_228_000_000, // 2026-12-14T06:00:00Z
    ),
];

/// **A1:** every supported platform × locale fixture parses to its
/// exact reset timestamp (T1: "parsed reset time/timezone
/// (locale-aware)").
#[test]
fn a1_fixtures_yield_the_exact_reset_timestamps() {
    for (platform, locale, banner, offset, expected) in FIXTURES {
        let notice = parse_limit_banner(platform, banner, OBSERVED, *offset)
            .unwrap_or_else(|| panic!("{platform}/{locale}: banner must parse: {banner}"));
        assert_eq!(
            notice.platform, *platform,
            "{platform}/{locale}: platform id"
        );
        assert_eq!(
            notice.locale, *locale,
            "{platform}/{locale}: matched locale"
        );
        assert!(
            !notice.raw_reset_text.is_empty(),
            "{platform}/{locale}: the raw reset fragment is carried"
        );
        assert_eq!(
            notice.reset_at_ms, *expected,
            "{platform}/{locale}: reset epoch ({banner})"
        );
    }
}

/// **T1:** banners without a parseable reset time produce no notice —
/// honest absence (INV-15), never a guessed reset.
#[test]
fn t1_banner_without_a_time_yields_no_notice() {
    assert!(parse_limit_banner("claude", "usage limit reached", OBSERVED, 0).is_none());
    assert!(parse_limit_banner("claude", "the report is ready", OBSERVED, 0).is_none());
}

/// **A1:** every supported locale is covered by the fixture table
/// (the full supported set, per T1).
#[test]
fn a1_every_supported_locale_has_a_fixture() {
    for locale in braid_model::rate_limit::SUPPORTED_LOCALES {
        assert!(
            FIXTURES.iter().any(|(_, l, ..)| l == locale),
            "locale {locale} has no fixture"
        );
    }
}
