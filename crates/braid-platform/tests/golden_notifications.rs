//! M24 T1 — golden (insta snapshot) tests for the notification copy
//! (`docs/milestones/M24.md`): the localized `(title, subtitle, body)`
//! triple for every alert kind and the long-title truncation rule, pinned
//! byte-for-byte.
//!
//! Plan acceptance criterion context (M24 T1): "golden/snapshot testing
//! (`insta`) for dashboards and notifications".

use braid_platform::{AlertKind, NotificationPayload, render_notification_copy_in};
use std::fmt::Write as _;

fn payload(
    kind: AlertKind,
    repo: &str,
    browser: &str,
    url: &str,
    title: &str,
) -> NotificationPayload {
    NotificationPayload {
        repo_name: repo.to_string(),
        browser: browser.to_string(),
        window_id: 1,
        tab_id: 7,
        url: url.to_string(),
        kind,
        raw_title: title.to_string(),
        ..NotificationPayload::default()
    }
}

/// Renders the `(title, subtitle, body)` triple as a stable JSON projection
/// for the snapshot files.
fn triple_json(kind: AlertKind, raw_title: &str) -> String {
    let (title, subtitle, body) = render_notification_copy_in(
        &payload(
            kind,
            "context-braid",
            "chromium",
            "https://gemini.google.com/app/abc123",
            raw_title,
        ),
        "en",
    );
    let mut out = String::from("{\n");
    let _ = writeln!(out, "  \"kind\": \"{kind:?}\",");
    let _ = writeln!(out, "  \"title\": {title:?},");
    let _ = writeln!(out, "  \"subtitle\": {subtitle:?},");
    let _ = writeln!(out, "  \"body\": {body:?}");
    out.push('}');
    out
}

/// The notification copy golden (M24 T1): every alert kind renders its
/// localized triple; the drop-inbox subtitle takes its own template.
#[test]
fn notification_copy_matches_the_golden() {
    // Deterministic locale for the snapshot (the renderer initializes the
    // system locale; tests pin `en` explicitly).
    rust_i18n::set_locale("en");
    insta::assert_snapshot!(
        "kind-needs-attention",
        &triple_json(AlertKind::NeedsAttention, "Refactor the CLI roster")
    );
    insta::assert_snapshot!(
        "kind-zip-ready",
        &triple_json(AlertKind::ZipReady, "Refactor the CLI roster")
    );
    insta::assert_snapshot!(
        "kind-turn-complete",
        &triple_json(AlertKind::TurnComplete, "Refactor the CLI roster")
    );
    insta::assert_snapshot!(
        "kind-drop-inbox-zip",
        &triple_json(AlertKind::DropInboxZip, "Refactor the CLI roster")
    );
}

/// The generic-copy fallback golden (M24 T1): vendor-identifiable or blank
/// titles never leak into the notification body.
#[test]
fn notification_fallback_copy_matches_the_golden() {
    rust_i18n::set_locale("en");
    insta::assert_snapshot!(
        "fallback-blank",
        &triple_json(AlertKind::NeedsAttention, "")
    );
    insta::assert_snapshot!(
        "fallback-vendor",
        &triple_json(AlertKind::NeedsAttention, "gemini")
    );
    insta::assert_snapshot!(
        "fallback-generic",
        &triple_json(AlertKind::NeedsAttention, "new chat")
    );
}

/// The truncation golden (M24 T1): titles beyond 110 chars are cut on a
/// char boundary with an ellipsis (notification copy contract).
#[test]
fn long_titles_truncate_on_char_boundaries() {
    rust_i18n::set_locale("en");
    let long = "\u{e9}".repeat(150);
    let (title, _subtitle, body) = render_notification_copy_in(
        &payload(
            AlertKind::NeedsAttention,
            "context-braid",
            "chromium",
            "https://gemini.google.com/app/abc123",
            &long,
        ),
        "en",
    );
    let mut out = String::from("{\n");
    let _ = writeln!(out, "  \"title_len\": {},", title.chars().count());
    let _ = writeln!(out, "  \"body_len\": {},", body.chars().count());
    let _ = writeln!(out, "  \"body\": {body:?}");
    out.push('}');
    insta::assert_snapshot!("long-title", &out, @"long-title");
}

// ==========================================================================
// M112 — Notification content, grouping and imagery
// (`docs/milestones/M112.md`). A1: snapshot tests for copy in all locales;
// no vendor-specific suffix lists in code. A2: per-session thread identity.
// ==========================================================================

use braid_platform::{
    AttachmentKind, InterruptionLevel, NotificationAttachment, RenderedCopy, detect_platform_entry,
    interruption_for, stamp_rendered_copy, thread_identifier,
};

/// A1: the copy renders in **all 14 locales** — one snapshot per locale
/// pins the full triple byte-for-byte (the Z.ai URL classifies, so the
/// registry-declared ` - Z.ai` suffix strips in every catalog).
#[test]
fn m112_a1_copy_matches_the_golden_in_every_locale() {
    for locale in braid_platform::SUPPORTED_LOCALES {
        let p = payload(
            AlertKind::NeedsAttention,
            "context-braid",
            "chromium",
            "https://chat.z.ai/c/abc123",
            "Refactor the CLI roster - Z.ai",
        );
        let (title, subtitle, body) = render_notification_copy_in(&p, locale);
        let mut out = String::from("{\n");
        let _ = writeln!(out, "  \"locale\": \"{locale}\",");
        let _ = writeln!(out, "  \"title\": {title:?},");
        let _ = writeln!(out, "  \"subtitle\": {subtitle:?},");
        let _ = writeln!(out, "  \"body\": {body:?}");
        out.push('}');
        insta::assert_snapshot!(format!("m112-locale-{locale}"), &out);
    }
}

/// A1: the registry carries the suffix data — `titleSuffixes` strips for
/// every platform that declares one, and the code keeps **no vendor
/// suffix literal** (the source scan is the pin).
#[test]
fn m112_a1_suffix_cleanup_is_registry_driven() {
    // Declared suffixes strip (Z.ai entry).
    let (title, _subtitle, body) = render_notification_copy_in(
        &payload(
            AlertKind::NeedsAttention,
            "repo",
            "chromium",
            "https://chat.z.ai/c/abc",
            "Ship it - Z.ai",
        ),
        "en",
    );
    assert_eq!(title, "repo");
    assert_eq!(body, "Ship it", "declared suffix stripped: {body}");
    // Google AI's search suffix strips on an AI-mode URL (google entry).
    let (_t, _s, body) = render_notification_copy_in(
        &payload(
            AlertKind::TurnComplete,
            "repo",
            "chromium",
            "https://www.google.com/search?q=x&udm=50",
            "Fix parser bug - Google Search",
        ),
        "en",
    );
    assert_eq!(body, "Fix parser bug", "google suffix strips on AI mode");
    // An unclassified URL never strips (the adapters provide the title).
    let (_t, _s, body) = render_notification_copy_in(
        &payload(
            AlertKind::TurnComplete,
            "repo",
            "chromium",
            "https://example.com/chat",
            "Plan - Z.ai",
        ),
        "en",
    );
    assert_eq!(body, "Plan - Z.ai", "unclassified URL keeps the title");

    // The code carries no vendor suffix literal (A1 pin): every suffix
    // lives in `registry/platforms.yaml` via the generated tables.
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/notify.rs"))
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<String>();
    for vendor in [
        " - Google Search",
        " - Recherche Google",
        " - Z.ai",
        " - Qwen",
        " - Gemini",
        " - DeepSeek",
        " | Z.ai",
        " | Qwen",
        " - Claude",
        " - ChatGPT",
    ] {
        assert!(
            !source.contains(vendor),
            "vendor suffix literal `{vendor}` leaked into code (A1)"
        );
    }
    // The generated tables carry the data.
    let zai = detect_platform_entry("https://chat.z.ai/c/abc").expect("z.ai classifies");
    assert_eq!(zai.title_suffixes, &[" - Z.ai", " | Z.ai"]);
}

/// A2: notifications for the same session stack in one thread — the
/// thread identifier follows the payload's session id, falling back to
/// the repo-scoped thread for payloads predating the field.
#[test]
fn m112_a2_thread_identifier_follows_the_session() {
    let mut p = payload(
        AlertKind::NeedsAttention,
        "repo",
        "chromium",
        "https://chat.z.ai/c/abc",
        "title",
    );
    p.session_id = Some("web:zai||conv-42".to_string());
    assert_eq!(thread_identifier(&p), "cb-session-web:zai||conv-42");
    p.session_id = None;
    assert_eq!(
        thread_identifier(&p),
        "cb-repo-repo",
        "legacy payloads keep the repo thread"
    );
    p.session_id = Some(String::new());
    assert_eq!(
        thread_identifier(&p),
        "cb-repo-repo",
        "an empty id is not a thread identity"
    );
}

/// T3: the interruption level by kind — time-sensitive demands a human,
/// passive is history-only, active is the interactive band.
#[test]
fn m112_t3_interruption_level_by_kind() {
    assert_eq!(
        interruption_for(AlertKind::NeedsAttention),
        InterruptionLevel::TimeSensitive
    );
    assert_eq!(
        interruption_for(AlertKind::TaskFailed),
        InterruptionLevel::TimeSensitive
    );
    assert_eq!(
        interruption_for(AlertKind::CiFailed),
        InterruptionLevel::TimeSensitive
    );
    assert_eq!(
        interruption_for(AlertKind::TaskReview),
        InterruptionLevel::Active
    );
    assert_eq!(
        interruption_for(AlertKind::PrUpdate),
        InterruptionLevel::Active
    );
    assert_eq!(
        interruption_for(AlertKind::ZipReady),
        InterruptionLevel::Passive
    );
    assert_eq!(
        interruption_for(AlertKind::DropInboxZip),
        InterruptionLevel::Passive
    );
    assert_eq!(
        interruption_for(AlertKind::TurnComplete),
        InterruptionLevel::Passive
    );
    assert_eq!(
        interruption_for(AlertKind::CiSucceeded),
        InterruptionLevel::Passive
    );
    // The wire names are stable snake_case (the Swift twin maps them).
    assert_eq!(
        serde_json::to_value(InterruptionLevel::TimeSensitive).unwrap(),
        "time_sensitive"
    );
}

/// T1: the adapter-provided turn summary becomes the body when the
/// payload carries one (the delivery tail gates it on the config opt-in).
#[test]
fn m112_t1_summary_becomes_the_body_when_present() {
    let mut p = payload(
        AlertKind::TurnComplete,
        "repo",
        "chromium",
        "https://chat.z.ai/c/abc",
        "Conversation - Z.ai",
    );
    p.summary = Some("Running the test suite — 42 passing".to_string());
    let (title, _subtitle, body) = render_notification_copy_in(&p, "en");
    assert_eq!(title, "repo");
    assert_eq!(body, "Running the test suite — 42 passing");
    // An empty summary falls back to the cleaned title.
    p.summary = Some("   ".to_string());
    let (_t, _s, body) = render_notification_copy_in(&p, "en");
    assert_eq!(
        body, "Conversation",
        "empty summary falls back to the cleaned title"
    );
}

/// T2: the truncation rule is per locale — the CJK catalogs declare a
/// tighter budget than the Latin ones.
#[test]
fn m112_t2_truncation_budget_is_per_locale() {
    let long = "word ".repeat(40);
    let mut p = payload(
        AlertKind::TurnComplete,
        "repo",
        "chromium",
        "https://example.com/chat",
        &long,
    );
    let (_t, _s, en) = render_notification_copy_in(&p, "en");
    let (_t, _s, ja) = render_notification_copy_in(&p, "ja");
    assert!(
        en.chars().count() <= 110,
        "en budget honored: {}",
        en.chars().count()
    );
    assert!(
        ja.chars().count() <= 55,
        "ja budget honored: {}",
        ja.chars().count()
    );
    assert!(
        en.chars().count() > ja.chars().count(),
        "CJK budget is tighter"
    );
    p.summary = Some(long.clone());
    let (_t, _s, body) = render_notification_copy_in(&p, "ja");
    assert!(
        body.chars().count() <= 55,
        "the summary truncates too: {}",
        body.chars().count()
    );
}

/// T1: `stamp_rendered_copy` pins the finalized copy onto the payload so
/// the app channel and the one-shot argv transport serve byte-identical
/// copy; the JSON round-trip keeps it (one parse shape for both
/// transports).
#[test]
fn m112_t1_stamped_copy_survives_the_wire() {
    let mut p = payload(
        AlertKind::NeedsAttention,
        "context-braid",
        "chromium",
        "https://chat.z.ai/c/abc",
        "Refactor the CLI roster - Z.ai",
    );
    p.session_id = Some("web:zai||conv-1".to_string());
    p.interruption = interruption_for(AlertKind::NeedsAttention);
    p.attachment = Some(NotificationAttachment {
        path: "/tmp/chart.png".to_string(),
        kind: AttachmentKind::Sparkline,
    });
    let stamped = stamp_rendered_copy(p);
    let json = serde_json::to_string(&stamped).unwrap();
    let round: braid_platform::NotificationPayload = serde_json::from_str(&json).unwrap();
    let rendered = round.rendered.clone().expect("the stamp survives the wire");
    assert_eq!(rendered.title, "context-braid");
    assert_eq!(rendered.body, "Refactor the CLI roster");
    assert_eq!(round.interruption, InterruptionLevel::TimeSensitive);
    assert_eq!(round.session_id.as_deref(), Some("web:zai||conv-1"));
    assert_eq!(
        round.attachment.as_ref().map(|a| a.kind),
        Some(AttachmentKind::Sparkline)
    );
    assert_eq!(thread_identifier(&round), "cb-session-web:zai||conv-1");
    // The rendered copy type round-trips too.
    let _copy: RenderedCopy =
        serde_json::from_str(&serde_json::to_string(&rendered).unwrap()).unwrap();
}

/// Back-compat: a pre-M112 argv line (7 fields) still parses — the new
/// fields default (`Active` interruption, no attachment/copy).
#[test]
fn m112_pre_m112_argv_payload_still_parses() {
    let legacy = r#"{"repo_name":"repo","browser":"chrome","window_id":1,"tab_id":2,"url":"https://chat.z.ai/c/1","kind":"needs_attention","raw_title":"x"}"#;
    let p: braid_platform::NotificationPayload = serde_json::from_str(legacy).unwrap();
    assert_eq!(p.interruption, InterruptionLevel::Active);
    assert!(p.session_id.is_none() && p.summary.is_none() && p.rendered.is_none());
    assert!(p.attachment.is_none() && p.relevance.is_none());
}
