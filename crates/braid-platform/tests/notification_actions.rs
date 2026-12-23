//! M113 tests — the per-kind notification action sets and their dynamic,
//! localized labels (`docs/milestones/M113.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the plan):
//! - **M113 T1** — "Define action sets per notification kind; implement
//!   handlers via the protocol with confirmation for risky actions (apply)."
//! - **M113 T2** — "Snooze (10 min/1 h/tomorrow) and custom mute durations;
//!   localized labels with dynamic durations."
//! - **M113 A2** — "Labels reflect the actual configured durations."
//!
//! The seam is the portable [`braid_platform::notify`] decision core: the
//! daemon stamps the resolved actions onto the payload once ("many
//! front-ends, one brain", the M112 pattern) and every front-end — the app
//! categories, the one-shot helper, the TS clients — consumes the same set.

use braid_platform::{
    AlertKind, NotificationAction, SUPPORTED_LOCALES, SnoozePreset, action_identifier,
    guarded_https_url, humanize_duration, notification_actions, render_action_label,
    snooze_until_ms,
};
use jiff::tz::TimeZone;

/// Every locale the workspace ships (`crates/braid-platform/locales/`) —
/// INV-07: a raw catalog key must never leak into user-visible copy.
const LOCALES: [&str; 14] = SUPPORTED_LOCALES;

fn actions_for(kind: AlertKind, mute_ms: u64, artifact: Option<&str>) -> Vec<NotificationAction> {
    notification_actions(kind, mute_ms, artifact)
}

/// M113 T1: the per-kind action sets, pinned in full — the plan's
/// vocabulary (Focus, Mute, Snooze, Open diff, Apply artifact, Open PR)
/// distributed per kind, at most three custom buttons per banner.
#[test]
fn action_sets_follow_the_plan_per_kind() {
    let mute = 1_800_000; // the configured default (M110: 30 min)
    let art = "https://chat.example/c/abc123/archive.zip";
    assert_eq!(
        actions_for(AlertKind::NeedsAttention, mute, None),
        vec![
            NotificationAction::Focus,
            NotificationAction::Snooze {
                preset: SnoozePreset::TenMinutes
            },
            NotificationAction::Snooze {
                preset: SnoozePreset::OneHour
            },
        ],
        "the attention banner focuses now or snoozes the noise away"
    );
    assert_eq!(
        actions_for(AlertKind::ZipReady, mute, Some(art)),
        vec![
            NotificationAction::ApplyArtifact {
                artifact_id: art.to_string()
            },
            NotificationAction::Mute { duration_ms: mute },
            NotificationAction::Focus,
        ],
        "a ready deliverable offers apply (with its id), the configured mute and focus"
    );
    assert_eq!(
        actions_for(AlertKind::DropInboxZip, mute, Some(art)),
        vec![
            NotificationAction::ApplyArtifact {
                artifact_id: art.to_string()
            },
            NotificationAction::Mute { duration_ms: mute },
            NotificationAction::Focus,
        ],
    );
    assert_eq!(
        actions_for(AlertKind::TurnComplete, mute, Some(art)),
        vec![
            NotificationAction::Focus,
            NotificationAction::Snooze {
                preset: SnoozePreset::TenMinutes
            },
            NotificationAction::Mute { duration_ms: mute },
        ],
        "the informational turn banner never offers a dead apply button"
    );
    assert_eq!(
        actions_for(AlertKind::TaskReview, mute, None),
        vec![
            NotificationAction::OpenDiff,
            NotificationAction::OpenPr { url: String::new() },
            NotificationAction::Focus,
        ],
    );
    assert_eq!(
        actions_for(AlertKind::TaskFailed, mute, None),
        vec![NotificationAction::Focus, NotificationAction::OpenDiff],
    );
    assert_eq!(
        actions_for(AlertKind::CiFailed, mute, None),
        vec![
            NotificationAction::Focus,
            NotificationAction::OpenRun { url: String::new() },
        ],
    );
    assert_eq!(
        actions_for(AlertKind::CiSucceeded, mute, None),
        vec![
            NotificationAction::OpenRun { url: String::new() },
            NotificationAction::Focus,
        ],
    );
    assert_eq!(
        actions_for(AlertKind::PrUpdate, mute, None),
        vec![
            NotificationAction::OpenPr { url: String::new() },
            NotificationAction::Focus,
        ],
    );
}

/// The honest-state clause (INV-15): when no artifact id resolves for the
/// zip-bearing kinds the apply button is omitted — never offered dead.
#[test]
fn apply_artifact_is_omitted_when_no_artifact_resolved() {
    let actions = actions_for(AlertKind::ZipReady, 1_800_000, None);
    assert_eq!(
        actions,
        vec![
            NotificationAction::Mute {
                duration_ms: 1_800_000
            },
            NotificationAction::Focus,
        ]
    );
    let actions = actions_for(AlertKind::DropInboxZip, 1_800_000, Some(""));
    assert_eq!(
        actions,
        vec![
            NotificationAction::Mute {
                duration_ms: 1_800_000
            },
            NotificationAction::Focus,
        ]
    );
}

/// M113 T2/A2: the mute action carries the actual configured duration and
/// its label humanizes exactly that value — never the hard-coded "30m".
#[test]
fn mute_label_reflects_the_resolved_duration() {
    rust_i18n::set_locale("en");
    for (ms, expected) in [
        (60_000, "Mute repo (1 minute)"),
        (1_800_000, "Mute repo (30 minutes)"),
        (3_600_000, "Mute repo (1 hour)"),
        (28_800_000, "Mute repo (8 hours)"),
    ] {
        let action = NotificationAction::Mute { duration_ms: ms };
        assert_eq!(
            render_action_label(&action, "en"),
            expected,
            "the label must humanize the carried duration ({ms} ms)"
        );
    }
}

/// M113 T2: the snooze presets render their pinned durations (and the
/// tomorrow preset its honest "until tomorrow" copy).
#[test]
fn snooze_labels_render_the_pinned_presets() {
    rust_i18n::set_locale("en");
    assert_eq!(
        render_action_label(
            &NotificationAction::Snooze {
                preset: SnoozePreset::TenMinutes
            },
            "en"
        ),
        "Snooze 10 minutes"
    );
    assert_eq!(
        render_action_label(
            &NotificationAction::Snooze {
                preset: SnoozePreset::OneHour
            },
            "en"
        ),
        "Snooze 1 hour"
    );
    assert_eq!(
        render_action_label(
            &NotificationAction::Snooze {
                preset: SnoozePreset::Tomorrow
            },
            "en"
        ),
        "Snooze until tomorrow"
    );
}

/// INV-07: every shipped locale renders every action label without echoing
/// a raw catalog key back.
#[test]
fn every_locale_renders_every_action_label() {
    let actions = [
        NotificationAction::Focus,
        NotificationAction::Mute {
            duration_ms: 1_800_000,
        },
        NotificationAction::Mute {
            duration_ms: 3_600_000,
        },
        NotificationAction::Snooze {
            preset: SnoozePreset::TenMinutes,
        },
        NotificationAction::Snooze {
            preset: SnoozePreset::OneHour,
        },
        NotificationAction::Snooze {
            preset: SnoozePreset::Tomorrow,
        },
        NotificationAction::OpenDiff,
        NotificationAction::OpenPr {
            url: "https://github.com/a/b/pull/7".to_string(),
        },
        NotificationAction::OpenRun {
            url: "https://ci.example/run/42".to_string(),
        },
        NotificationAction::ApplyArtifact {
            artifact_id: "art-1".to_string(),
        },
    ];
    for locale in LOCALES {
        for action in &actions {
            let label = render_action_label(action, locale);
            assert!(
                !label.contains("notif.action")
                    && !label.contains("notif.duration")
                    && !label.is_empty(),
                "locale {locale} echoes a raw key for {action:?}: {label:?}"
            );
        }
    }
}

/// The macOS UN action identifiers are stable wire contracts — the app
/// categories, the one-shot delegate and the tests key on them.
#[test]
fn action_identifiers_are_stable() {
    assert_eq!(action_identifier(&NotificationAction::Focus), "cb-focus");
    assert_eq!(
        action_identifier(&NotificationAction::Mute { duration_ms: 1 }),
        "cb-mute"
    );
    assert_eq!(
        action_identifier(&NotificationAction::Snooze {
            preset: SnoozePreset::TenMinutes
        }),
        "cb-snooze-10m"
    );
    assert_eq!(
        action_identifier(&NotificationAction::Snooze {
            preset: SnoozePreset::OneHour
        }),
        "cb-snooze-1h"
    );
    assert_eq!(
        action_identifier(&NotificationAction::Snooze {
            preset: SnoozePreset::Tomorrow
        }),
        "cb-snooze-tomorrow"
    );
    assert_eq!(
        action_identifier(&NotificationAction::OpenDiff),
        "cb-open-diff"
    );
    assert_eq!(
        action_identifier(&NotificationAction::OpenPr { url: String::new() }),
        "cb-open-pr"
    );
    assert_eq!(
        action_identifier(&NotificationAction::OpenRun { url: String::new() }),
        "cb-open-run"
    );
    assert_eq!(
        action_identifier(&NotificationAction::ApplyArtifact {
            artifact_id: String::new()
        }),
        "cb-apply-artifact"
    );
}

/// M113 T2: the snooze presets resolve to honest bounded windows. The
/// fixed presets are plain arithmetic; `Tomorrow` is the next calendar
/// day's 09:00 in the daemon's local timezone (the wake-morning rule).
#[test]
fn snooze_until_resolves_the_presets() {
    let utc = TimeZone::UTC;
    // 2026-12-23T14:30:00Z (the M111 harness epoch).
    let t0 = 1_797_157_800_000_u64;
    assert_eq!(
        snooze_until_ms(SnoozePreset::TenMinutes, t0, &utc),
        t0 + 600_000,
        "10 minutes is plain arithmetic"
    );
    assert_eq!(
        snooze_until_ms(SnoozePreset::OneHour, t0, &utc),
        t0 + 3_600_000,
    );
    // t0 = 2026-12-23T14:30:00Z; tomorrow's 09:00 UTC is the next
    // midnight + 9 h — 18.5 h away.
    let until = snooze_until_ms(SnoozePreset::Tomorrow, t0, &utc);
    let day_ms = 86_400_000_u64;
    let nine = 9 * 3_600_000_u64;
    let midnight = t0 - (t0 % day_ms);
    let expected = midnight + day_ms + nine;
    assert_eq!(until, expected, "tomorrow = next day's local 09:00");
    // An early-morning stamp still lands on the NEXT day's 09:00 (the
    // "tomorrow" promise, never "later this morning").
    let early = midnight + 3 * 3_600_000_u64; // 03:00 local day 1
    assert_eq!(
        snooze_until_ms(SnoozePreset::Tomorrow, early, &utc),
        midnight + day_ms + nine,
    );
}

/// INV-11 (untrusted content is data): the URL-opening actions only ever
/// open https deep links — the same constraint the `open_url` action spec
/// pins — so a hostile page title/url cannot aim local schemes or files.
#[test]
fn url_actions_guard_the_scheme() {
    assert_eq!(
        guarded_https_url("https://github.com/a/b/pull/7"),
        Some("https://github.com/a/b/pull/7".to_string())
    );
    for hostile in [
        "http://github.com/a/b/pull/7",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "",
    ] {
        assert_eq!(
            guarded_https_url(hostile),
            None,
            "{hostile:?} must not pass the https guard"
        );
    }
}

/// Back-compat (the M112 clause): a pre-M113 payload line (no `actions`
/// field) still decodes — the front-ends render the legacy two-button
/// banner from their static fallback category. Unknown top-level fields
/// stay ignored, and the externally-tagged string form of the unit
/// variants round-trips.
#[test]
fn payload_without_actions_field_decodes() {
    let line = r#"{"repo_name":"braid","browser":"chrome","window_id":1,"tab_id":2,"url":"https://chat.example/c/x","kind":"needs_attention","raw_title":"agent"}"#;
    let payload: braid_platform::NotificationPayload =
        serde_json::from_str(line).expect("a pre-M113 payload must keep parsing");
    assert!(payload.actions.is_empty());

    let with_actions = r#"{"repo_name":"braid","browser":"chrome","window_id":1,"tab_id":2,"url":"","kind":"needs_attention","raw_title":"","actions":[{"action":"focus","label":"Focus Tab"},{"action":"open_pr","url":"https://github.com/a/b/pull/7","label":"Open PR"}],"some_future_field":true}"#;
    let payload: braid_platform::NotificationPayload =
        serde_json::from_str(with_actions).expect("unknown fields stay ignored");
    let actions: Vec<NotificationAction> = payload
        .actions
        .into_iter()
        .map(|view| view.action)
        .collect();
    assert_eq!(
        actions,
        vec![
            NotificationAction::Focus,
            NotificationAction::OpenPr {
                url: "https://github.com/a/b/pull/7".to_string()
            },
        ]
    );
}

/// The humanizer is shared: minutes under the hour, hours from it, and the
/// plural form follows the locale's rule (INV-07).
#[test]
fn humanize_duration_follows_the_locale_plural_rules() {
    assert_eq!(humanize_duration("en", 60_000), "1 minute");
    assert_eq!(humanize_duration("en", 1_800_000), "30 minutes");
    assert_eq!(humanize_duration("en", 3_600_000), "1 hour");
    assert_eq!(humanize_duration("en", 7_200_000), "2 hours");
    // Russian distinguishes 2–4 (few) and 5+ (many).
    assert_eq!(humanize_duration("ru", 7_200_000), "2 часа");
    assert_eq!(humanize_duration("ru", 18_000_000), "5 часов");
}
