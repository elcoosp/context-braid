//! Criterion timing bench for the M70 corrections + local-learning layer
//! (`docs/milestones/M70.md`): the correction lookup at match time (the
//! hot path every dashboard pass takes), the logistic alias updates and
//! the alias-influenced scoring. Runs with
//! `cargo bench -p braid-model --bench corrections_criterion`.

use braid_model::corrections::{
    ConversationKey, CorrectionAction, CorrectionLayer, LearnedAliases, MatchCorrection,
};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_v2::{MatchContext, match_tab_v2};
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::HashMap;
use std::hint::black_box;
use std::path::PathBuf;

const CONVERSATIONS: usize = 512;

fn repos() -> Vec<(String, PathBuf)> {
    (0..24)
        .map(|index| {
            (
                format!("repo-{index:02}"),
                PathBuf::from(format!("/repos/repo-{index:02}")),
            )
        })
        .collect()
}

fn tab(index: usize) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 1,
        tab_id: i64::try_from(index).unwrap_or(0),
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/{index}"),
        title: format!("review thread {index} on the export flow"),
        context_snippet: String::new(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// Half the conversations carry a pin correction, keyed by the same
/// `(platform, conversation_id)` the match consults.
fn corrections() -> CorrectionLayer {
    let mut layer = CorrectionLayer::new();
    for index in 0..CONVERSATIONS / 2 {
        layer.remember(MatchCorrection {
            key: ConversationKey {
                platform: "chrome".into(),
                conversation_id: format!("https://chat.example.com/c/{index}"),
            },
            action: CorrectionAction::Pin {
                repo: format!("repo-{:02}", index % 24),
            },
            updated_ms: 1_000,
        });
    }
    layer
}

fn aliases() -> LearnedAliases {
    let mut aliases = LearnedAliases::new();
    // 64 learned product aliases (the T2 logistic ladder state).
    for index in 0..64usize {
        aliases.apply_feedback(
            &format!("product{index:02}"),
            &format!("repo-{index:02}"),
            true,
            1_000,
        );
    }
    aliases
}

fn bench_correction_lookup(c: &mut Criterion) {
    let mut group = c.benchmark_group("m70_learning");
    let candidates = repos();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let corrections = corrections();
    let aliases = aliases();
    let ctx = MatchContext::new(&candidates, &inherited)
        .aliases(&aliases)
        .corrections(&corrections);
    group.bench_function("match_512_tabs_with_corrections_and_aliases", |b| {
        b.iter(|| {
            for index in 0..CONVERSATIONS {
                let _ = black_box(match_tab_v2(black_box(&tab(index)), black_box(&ctx)));
            }
        });
    });
    group.bench_function("alias_feedback_512_updates", |b| {
        b.iter(|| {
            let mut aliases = LearnedAliases::new();
            for index in 0..CONVERSATIONS {
                aliases.apply_feedback(
                    black_box(&format!("product{:02}", index % 64)),
                    black_box(&format!("repo-{:02}", index % 64)),
                    index % 2 == 0,
                    u64::try_from(index).unwrap_or(0),
                );
            }
            aliases
        });
    });
    group.finish();
}

criterion_group!(benches, bench_correction_lookup);
criterion_main!(benches);
