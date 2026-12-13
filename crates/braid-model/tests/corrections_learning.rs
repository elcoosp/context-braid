//! The M70 corrections and local-learning tests (`docs/milestones/M70.md`).
//!
//! Pin the acceptance criteria:
//!
//! > **A1.** A corrected binding persists across browser/daemon restarts
//! > and applies to the same conversation URL.
//! > **A2.** After 5 corrections, replaying the labeled corpus shows
//! > improved precision for that user simulation.
//! > **A3.** No learned data leaves the device.
//!
//! A1's durable half (SQLite reopen) lives in `braid-store`'s tests; this
//! file pins the model contract the daemon and store share: corrections
//! keyed by `(platform, conversation_id)` decide the match, learned
//! aliases carry inspectable logistic weights, and everything round-trips
//! through a local-only JSON export (no network type anywhere in the
//! surface).

use braid_model::corrections::{
    AliasEntry, ConversationKey, CorrectionAction, CorrectionLayer, LearnedAliases, MatchCorrection,
};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_v2::{MatchContext, MatchDecision, match_tab_v2};
use std::collections::HashMap;
use std::path::PathBuf;

fn repos() -> Vec<(String, PathBuf)> {
    vec![
        ("cli".into(), PathBuf::from("/repos/cli")),
        (
            "guiwright".into(),
            PathBuf::from("/Users/dev/repos/guiwright"),
        ),
        ("oxide-core".into(), PathBuf::from("/repos/oxide-core")),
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

fn key(platform: &str, conversation: &str) -> ConversationKey {
    ConversationKey {
        platform: platform.to_string(),
        conversation_id: conversation.to_string(),
    }
}

/// A1 (model contract): a pinned conversation binds its repo on the same
/// conversation URL; unpin removes the decision; the decision rides the
/// `(platform, conversation_id)` key, not the tab id.
#[test]
fn pin_applies_to_the_same_conversation_and_unpin_removes_it() {
    let repos = repos();
    let conversation = key("chrome", "https://chat.example.com/c/thread");
    let mut corrections = CorrectionLayer::new();
    corrections.remember(MatchCorrection {
        key: conversation.clone(),
        action: CorrectionAction::Pin {
            repo: "oxide-core".into(),
        },
        updated_ms: 1_000,
    });

    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let ctx = MatchContext {
        user_binding: corrections.binding_for(&conversation),
        ..MatchContext::new(&repos, &inherited)
    };
    // The conversation URL is identical, the tab id is new — the pin
    // still applies (persisted by conversation, not by tab id).
    let mut fresh_tab = tab("https://chat.example.com/c/thread", "fix cli bug");
    fresh_tab.tab_id = 777;
    let decision = match_tab_v2(&fresh_tab, &ctx);
    match decision {
        MatchDecision::Bind(outcome) => assert_eq!(outcome.repo, "oxide-core"),
        other => panic!("expected the pinned bind, got {other:?}"),
    }

    corrections.remove(&conversation);
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let ctx = MatchContext {
        user_binding: corrections.binding_for(&conversation),
        ..MatchContext::new(&repos, &inherited)
    };
    assert_eq!(match_tab_v2(&fresh_tab, &ctx), MatchDecision::Unassigned);
}

/// A "not repo X" correction must remove that repo from the candidates —
/// a wrong match gets a remedy instead of renaming things.
#[test]
fn never_match_excludes_the_rejected_repo() {
    let repos = repos();
    let conversation = key("chrome", "https://chat.example.com/c/thread");
    let mut corrections = CorrectionLayer::new();
    corrections.remember(MatchCorrection {
        key: conversation.clone(),
        action: CorrectionAction::Never {
            repo: "guiwright".into(),
        },
        updated_ms: 1_000,
    });
    // The haystack alone would bind guiwright; with it excluded the next
    // candidate wins instead.
    let filtered: Vec<(String, PathBuf)> = repos
        .iter()
        .filter(|(name, _)| !corrections.excludes(&conversation, name))
        .cloned()
        .collect();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let ctx = MatchContext::new(&filtered, &inherited);
    let t = tab("https://chat.example.com/c/thread", "review guiwright diff");
    let decision = match_tab_v2(&t, &ctx);
    match decision {
        MatchDecision::Bind(outcome) => assert_ne!(outcome.repo, "guiwright"),
        MatchDecision::Unassigned | MatchDecision::Ambiguous(_) => {}
    }
    // An ignored conversation is skipped entirely by the caller.
    corrections.remember(MatchCorrection {
        key: conversation.clone(),
        action: CorrectionAction::Ignore,
        updated_ms: 2_000,
    });
    assert!(corrections.is_ignored(&conversation));
}

/// T2: alias feedback is a bounded, inspectable logistic update — positive
/// evidence raises the weight, negative decays it, and both stay in range.
#[test]
fn alias_weights_update_logistically_and_stay_bounded() {
    let mut aliases = LearnedAliases::new();
    for _ in 0..3 {
        aliases.apply_feedback("gw", "guiwright", true, 1_000);
    }
    let entry = aliases.lookup("gw").expect("alias learned");
    assert_eq!(entry.repo, "guiwright");
    let after_positive = entry.weight;
    assert!(after_positive > 0.5 && after_positive <= 0.95);

    aliases.apply_feedback("gw", "guiwright", false, 2_000);
    let entry = aliases.lookup("gw").expect("alias kept after decay");
    assert!(entry.weight < after_positive);
    assert!(entry.weight >= 0.05);
}

/// The learned alias participates in matching: a title that only carries
/// the alias binds the alias's repository with the learned weight.
#[test]
fn learned_alias_binds_its_repository() {
    let repos = repos();
    let mut aliases = LearnedAliases::new();
    for _ in 0..3 {
        aliases.apply_feedback("gw", "guiwright", true, 1_000);
    }
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let ctx = MatchContext::new(&repos, &inherited).aliases(&aliases);
    let t = tab("https://chat.example.com/c/thread", "gw standup notes");
    let decision = match_tab_v2(&t, &ctx);
    match decision {
        MatchDecision::Bind(outcome) => {
            assert_eq!(outcome.repo, "guiwright");
            assert!(outcome.reasons.iter().any(|r| r.contains("gw")));
        }
        other => panic!("expected the alias bind, got {other:?}"),
    }
}

/// T3 + A3: learning state exports to and imports back from a local JSON
/// document, resets cleanly, and the surface carries no network types —
/// the learned data only ever moves when the user asks for the file.
#[test]
fn learning_exports_imports_and_resets() {
    let mut aliases = LearnedAliases::new();
    aliases.apply_feedback("gw", "guiwright", true, 1_000);
    aliases.apply_feedback("oc", "oxide-core", true, 1_000);
    let mut corrections = CorrectionLayer::new();
    corrections.remember(MatchCorrection {
        key: key("chrome", "https://chat.example.com/c/thread"),
        action: CorrectionAction::Pin {
            repo: "guiwright".into(),
        },
        updated_ms: 2_000,
    });

    let exported = braid_model::corrections::export_learning(
        &corrections,
        &aliases,
        &braid_model::ProjectDirectory::new(),
    );
    assert!(
        exported.contains("guiwright"),
        "the export is inspectable JSON"
    );

    let (restored_corrections, restored_aliases, _) =
        braid_model::corrections::import_learning(&exported).expect("the export re-imports");
    assert!(restored_aliases.lookup("gw").is_some());
    assert!(!restored_corrections.is_ignored(&key("safari", "https://x")));
    assert!(
        restored_corrections
            .binding_for(&key("chrome", "https://chat.example.com/c/thread"))
            .is_some()
    );

    // The reset-learning button (T3) clears both families.
    let removed = corrections.clear() + aliases.clear();
    assert!(removed > 0);
    assert!(aliases.lookup("gw").is_none());
    assert!(
        corrections
            .binding_for(&key("chrome", "https://chat.example.com/c/thread"))
            .is_none()
    );
}

/// Alias entries are inspectable and deletable (T2: "show learned aliases
/// in settings with delete").
#[test]
fn alias_entries_are_inspectable_and_deletable() {
    let mut aliases = LearnedAliases::new();
    aliases.apply_feedback("gw", "guiwright", true, 1_000);
    aliases.apply_feedback("oc", "oxide-core", true, 1_000);
    let entries: Vec<AliasEntry> = aliases.entries().cloned().collect();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|e| e.alias == "oc"));
    aliases.remove("oc");
    assert!(aliases.lookup("oc").is_none());
}
