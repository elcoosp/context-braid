//! The M70 corrections→match policy tests (`docs/milestones/M70.md` T1).
//!
//! Pins the acceptance criterion:
//!
//! > **A1.** A corrected binding persists across browser/daemon restarts
//! > and applies to the same conversation URL.
//!
//! The *apply* half of A1 lives here at the engine level: the persisted
//! correction layer rides the `MatchContext` and decides — "Pin" is the
//! strongest signal, "not repo X" removes the candidate, "Ignore this
//! tab" never matches, and the `(platform, conversation_id)` key maps
//! deterministically from the tab payload (conversation id, URL fallback).

use braid_model::corrections::{
    ConversationKey, CorrectionAction, CorrectionLayer, MatchCorrection,
};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_v2::{MatchContext, MatchDecision, match_tab_v2};
use std::collections::HashMap;
use std::path::PathBuf;

fn repos() -> Vec<(String, PathBuf)> {
    vec![
        ("invoice-api".into(), PathBuf::from("/repos/invoice-api")),
        (
            "notes-app-server".into(),
            PathBuf::from("/repos/notes-app-server"),
        ),
    ]
}

fn tab(url: &str, title: &str) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 3,
        tab_id: 9,
        opener_tab_id: None,
        incognito: false,
        url: url.into(),
        title: title.into(),
        context_snippet: String::new(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 100,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn layer(correction: MatchCorrection) -> CorrectionLayer {
    let mut layer = CorrectionLayer::new();
    layer.remember(correction);
    layer
}

fn correction(url: &str, action: CorrectionAction) -> MatchCorrection {
    MatchCorrection {
        key: ConversationKey::for_tab("chrome", None, url),
        action,
        updated_ms: 1_000,
    }
}

/// T1 — "Pin this conversation to repo X": the correction decides even
/// when the evidence names nothing (the user's word is the evidence).
#[test]
fn a_pin_correction_binds_the_pinned_repository() {
    let candidates = repos();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let pinned = layer(correction(
        "https://chat.example.com/c/77",
        CorrectionAction::Pin {
            repo: "invoice-api".into(),
        },
    ));
    let ctx = MatchContext::new(&candidates, &inherited).corrections(&pinned);
    let decision = match_tab_v2(
        &tab("https://chat.example.com/c/77", "untitled thread"),
        &ctx,
    );
    match decision {
        MatchDecision::Bind(outcome) => {
            assert_eq!(outcome.repo, "invoice-api");
            assert!(
                outcome
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("user pinned")),
                "the bind explains the correction: {:?}",
                outcome.reasons
            );
        }
        other => panic!("the pin must bind decisively, got {other:?}"),
    }
}

/// T1 — "This is not repo X": the rejected repository is not a candidate,
/// so the conversation stays unassigned instead of guessing.
#[test]
fn a_never_correction_excludes_the_rejected_repository() {
    // Without the correction the title binds notes-app-server outright.
    let candidates = repos();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let plain = MatchContext::new(&candidates, &inherited);
    assert!(matches!(
        match_tab_v2(&tab("https://chat.example.com/c/5", "working on notes-app-server"), &plain),
        MatchDecision::Bind(outcome) if outcome.repo == "notes-app-server"
    ));

    let candidates = repos();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let rejected = layer(correction(
        "https://chat.example.com/c/5",
        CorrectionAction::Never {
            repo: "notes-app-server".into(),
        },
    ));
    let ctx = MatchContext::new(&candidates, &inherited).corrections(&rejected);
    let decision = match_tab_v2(
        &tab(
            "https://chat.example.com/c/5",
            "working on notes-app-server",
        ),
        &ctx,
    );
    assert!(
        matches!(decision, MatchDecision::Unassigned),
        "the rejected repo must not bind, got {decision:?}"
    );
}

/// T1 — "Ignore this tab": no matching, no grouping (the engine returns
/// unassigned whatever the evidence says).
#[test]
fn an_ignore_correction_never_matches() {
    let candidates = repos();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let ignored = layer(correction(
        "https://chat.example.com/c/6",
        CorrectionAction::Ignore,
    ));
    let ctx = MatchContext::new(&candidates, &inherited).corrections(&ignored);
    let decision = match_tab_v2(
        &tab("https://chat.example.com/c/6", "invoice-api review notes"),
        &ctx,
    );
    assert!(
        matches!(decision, MatchDecision::Unassigned),
        "ignored conversations never match, got {decision:?}"
    );
}

/// T1 — corrections key on `(platform, conversation_id)`, falling back to
/// the URL for reporters predating the M39 identity field; a reporter-supplied
/// conversation id and a URL correction are different keys.
#[test]
fn the_conversation_key_prefers_the_reporter_identity_and_falls_back_to_the_url() {
    assert_eq!(
        ConversationKey::for_tab("chrome", Some("conv-77"), "https://chat.example.com/c/77"),
        ConversationKey {
            platform: "chrome".into(),
            conversation_id: "conv-77".into(),
        },
        "the reporter-computed identity wins (M39)"
    );
    assert_eq!(
        ConversationKey::for_tab("chrome", None, "https://chat.example.com/c/77"),
        ConversationKey {
            platform: "chrome".into(),
            conversation_id: "https://chat.example.com/c/77".into(),
        },
        "the URL is the fallback (A1: applies to the same conversation URL)"
    );
    assert_ne!(
        ConversationKey::for_tab("chrome", Some("conv-77"), "https://chat.example.com/c/77"),
        ConversationKey::for_tab("brave", Some("conv-77"), "https://chat.example.com/c/77"),
        "the platform is part of the key"
    );
}

/// A1 — a pinned conversation with the SAME url binds even when the tab
/// identity (window/tab id) changed: corrections survive tab-id reuse.
#[test]
fn the_correction_applies_to_the_same_url_after_a_tab_id_change() {
    let candidates = repos();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let moved_pin = layer(correction(
        "https://chat.example.com/c/77",
        CorrectionAction::Pin {
            repo: "notes-app-server".into(),
        },
    ));
    let ctx = MatchContext::new(&candidates, &inherited).corrections(&moved_pin);
    // Same URL, different tab id and window: the key still matches.
    let mut moved = tab("https://chat.example.com/c/77", "untitled thread");
    moved.window_id = 11;
    moved.tab_id = 42;
    assert!(matches!(
        match_tab_v2(&moved, &ctx),
        MatchDecision::Bind(outcome) if outcome.repo == "notes-app-server"
    ));
}
