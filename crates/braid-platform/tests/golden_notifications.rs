//! M24 T1 — golden (insta snapshot) tests for the notification copy
//! (`docs/milestones/M24.md`): the localized `(title, subtitle, body)`
//! triple for every alert kind and the long-title truncation rule, pinned
//! byte-for-byte.
//!
//! Plan acceptance criterion context (M24 T1): "golden/snapshot testing
//! (`insta`) for dashboards and notifications".

use braid_platform::{AlertKind, NotificationPayload, render_notification_copy};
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
    }
}

/// Renders the `(title, subtitle, body)` triple as a stable JSON projection
/// for the snapshot files.
fn triple_json(kind: AlertKind, raw_title: &str) -> String {
    let (title, subtitle, body) = render_notification_copy(&payload(
        kind,
        "context-braid",
        "chromium",
        "https://gemini.google.com/app/abc123",
        raw_title,
    ));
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
    let (title, _subtitle, body) = render_notification_copy(&payload(
        AlertKind::NeedsAttention,
        "context-braid",
        "chromium",
        "https://gemini.google.com/app/abc123",
        &long,
    ));
    let mut out = String::from("{\n");
    let _ = writeln!(out, "  \"title_len\": {},", title.chars().count());
    let _ = writeln!(out, "  \"body_len\": {},", body.chars().count());
    let _ = writeln!(out, "  \"body\": {body:?}");
    out.push('}');
    insta::assert_snapshot!("long-title", &out, @"long-title");
}
