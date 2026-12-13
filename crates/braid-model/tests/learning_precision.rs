//! The M70 local-learning evaluation (`docs/milestones/M70.md` T2/A2).
//!
//! Pins the acceptance criterion:
//!
//! > **A2.** After 5 corrections, replaying the labeled corpus shows
//! > improved precision for that user simulation.
//!
//! The corpus is labeled by construction (the same rule as the M69 gate,
//! `tests/match_corpus`). Five conversations carry only the product name
//! (`Billflow`) in their titles — a whole-word hit against the hyphenated
//! repo name is impossible, so nothing binds before learning. The user
//! pins those five conversations to their true repository; every pin
//! feeds the title token as a positive alias (the "product name vs repo
//! name" case, T2). Replaying the corpus afterwards binds all five
//! corrected conversations **and** three previously-unseen conversations
//! of the same product, which now bind through the learned alias alone —
//! precision 0/8 → 8/8, driven by the learning, not by the labels.

use braid_model::corrections::{
    ConversationKey, CorrectionAction, CorrectionLayer, LearnedAliases, MatchCorrection,
};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_v2::{MatchContext, MatchDecision, match_tab_v2};
use std::collections::HashMap;
use std::path::PathBuf;

const PRODUCT: &str = "Billflow";
const REPO: &str = "billflow-api";
/// The five corrected conversations (A2: "after 5 corrections").
const CORRECTED_URLS: [usize; 5] = [0, 1, 2, 3, 4];
/// Three previously-unseen conversations of the same product.
const UNSEEN_URLS: [usize; 3] = [10, 11, 12];

fn repos() -> Vec<(String, PathBuf)> {
    vec![
        (REPO.to_string(), PathBuf::from(format!("/repos/{REPO}"))),
        (
            "mailhub-service".into(),
            PathBuf::from("/repos/mailhub-service"),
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

/// The corpus: the corrected conversations plus the unseen ones, titled
/// with the product name only.
fn corpus() -> Vec<(String, String)> {
    CORRECTED_URLS
        .iter()
        .chain(UNSEEN_URLS.iter())
        .map(|index| {
            (
                format!("https://chat.example.com/c/{index}"),
                format!("{PRODUCT} monthly export failed"),
            )
        })
        .collect()
}

/// The user simulation (T2): five pins, each feeding the product token as
/// a positive alias — the logistic update `w ← w + rate × (1 − w)`.
fn simulate_user() -> (CorrectionLayer, LearnedAliases) {
    let mut corrections = CorrectionLayer::new();
    let mut aliases = LearnedAliases::new();
    for index in CORRECTED_URLS {
        let url = format!("https://chat.example.com/c/{index}");
        corrections.remember(MatchCorrection {
            key: ConversationKey::for_tab("chrome", None, &url),
            action: CorrectionAction::Pin {
                repo: REPO.to_string(),
            },
            updated_ms: u64::try_from(index).unwrap_or(0) + 1_000,
        });
        aliases.apply_feedback(
            "billflow",
            REPO,
            true,
            u64::try_from(index).unwrap_or(0) + 1_000,
        );
    }
    (corrections, aliases)
}

fn replay(
    corpus: &[(String, String)],
    corrections: Option<&CorrectionLayer>,
    aliases: Option<&LearnedAliases>,
) -> usize {
    let candidates = repos();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let ctx = MatchContext::new(&candidates, &inherited);
    let ctx = match (corrections, aliases) {
        (Some(c), Some(a)) => ctx.corrections(c).aliases(a),
        (Some(c), None) => ctx.corrections(c),
        (None, Some(a)) => ctx.aliases(a),
        (None, None) => ctx,
    };
    corpus
        .iter()
        .filter(|(url, title)| {
            matches!(
                match_tab_v2(&tab(url, title), &ctx),
                MatchDecision::Bind(outcome) if outcome.repo == REPO
            )
        })
        .count()
}

/// A2 — after the 5-correction user simulation, replaying the labeled
/// corpus improves precision: 0/8 before (nothing binds a product-only
/// title), 8/8 after (pins decide for the corrected conversations; the
/// learned alias alone carries the unseen ones over the threshold).
#[test]
fn five_corrections_improve_the_corpus_precision() {
    let corpus = corpus();
    assert_eq!(replay(&corpus, None, None), 0, "no learning: nothing binds");

    let (corrections, aliases) = simulate_user();
    assert_eq!(
        corrections.len(),
        5,
        "the user corrected five conversations"
    );
    let entry = aliases
        .lookup("billflow")
        .expect("the product token is learned");
    assert_eq!(entry.repo, REPO);
    assert!(
        (entry.weight - 0.95).abs() < 1e-9,
        "five positive updates saturate at the ceiling, got {}",
        entry.weight
    );

    assert_eq!(
        replay(&corpus, Some(&corrections), Some(&aliases)),
        corpus.len(),
        "A2: every corpus conversation binds the labeled repo after learning"
    );

    // The unseen conversations bind through the learned alias alone (no
    // correction exists for their URLs): 0.70 × 0.95 = 0.665 ≥ θ.
    let unseen: Vec<(String, String)> = UNSEEN_URLS
        .iter()
        .map(|index| {
            (
                format!("https://chat.example.com/c/{index}"),
                format!("{PRODUCT} monthly export failed"),
            )
        })
        .collect();
    assert_eq!(
        replay(&unseen, Some(&corrections), Some(&aliases)),
        unseen.len(),
        "the learned alias generalizes to unseen conversations"
    );
    assert_eq!(
        replay(&unseen, None, Some(&aliases)),
        unseen.len(),
        "and the alias channel alone (no corrections) is what carries them"
    );
}
