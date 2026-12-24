//! M117 bench (`docs/milestones/M117.md`, INV-16): the Focus-preset
//! switch's hot paths — the overlay apply/revert cycle the Focus Filter
//! intent performs, and the effective-set recomputation the decision tail
//! runs per delivery while a preset gates it. The A1 bound is 1 s; the
//! honest numbers are micros, so the budget is never the intent's risk.

use braid_daemon::state::DaemonState;
use braid_model::config_notify::{ActiveFocus, FocusConfig, FocusPreset};
use braid_model::notify_policy::NotificationPolicy;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// A state with `policies` explicit M110 entries and the `work → deep_work`
/// preset mapped — the production shape the bench scales.
fn state_with(policies: usize) -> DaemonState {
    let fake = std::sync::Arc::new(braid_platform::FakePlatform::new());
    let (tx, _rx) = tokio::sync::broadcast::channel(8);
    let mut st = DaemonState::new(braid_model::BraidConfig::default(), tx, fake.handles());
    st.config.notifications.policies = (0..policies)
        .map(|index| NotificationPolicy {
            id: format!("policy-{index}"),
            scope: braid_model::notify_policy::PolicyScope::Global,
            kinds: None,
            conditions: braid_model::notify_policy::PolicyConditions::default(),
            actions: vec![braid_model::notify_policy::PolicyAction::Banner],
            digest: None,
            rate_limit: None,
            escalation: None,
            enabled: true,
            sound: None,
        })
        .collect();
    st.config.notifications.focus = FocusConfig {
        map: [("work".to_string(), "deep_work".to_string())]
            .into_iter()
            .collect(),
        presets: [(
            "deep_work".to_string(),
            FocusPreset {
                paused: false,
                enable: vec!["policy-0".to_string()],
                disable: (1..policies)
                    .map(|index| format!("policy-{index}"))
                    .collect(),
            },
        )]
        .into_iter()
        .collect(),
    };
    st
}

fn bench_focus_presets(c: &mut Criterion) {
    let mut group = c.benchmark_group("focus_presets");
    for policies in [16usize, 64] {
        group.bench_function(format!("apply_revert_cycle_among_{policies}"), |b| {
            let mut st = state_with(policies);
            b.iter(|| {
                // The intent's apply: the overlay engages, the switched set
                // is computed for the honest answer, the exit clears it.
                st.config.notifications.active_focus = Some(ActiveFocus {
                    mode: "work".to_string(),
                    preset: "deep_work".to_string(),
                });
                black_box(st.config.notifications.effective_policies());
                st.config.notifications.active_focus = None;
                black_box(st.config.notifications.effective_policies());
            });
        });
        group.bench_function(
            format!("effective_set_while_active_among_{policies}"),
            |b| {
                let mut st = state_with(policies);
                st.config.notifications.active_focus = Some(ActiveFocus {
                    mode: "work".to_string(),
                    preset: "deep_work".to_string(),
                });
                b.iter(|| black_box(st.config.notifications.effective_policies()));
            },
        );
    }
    group.finish();
}

criterion_group!(benches, bench_focus_presets);
criterion_main!(benches);
