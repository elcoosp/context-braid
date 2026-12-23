//! Criterion notification-actions bench (M113, `docs/milestones/M113.md`):
//! the per-delivery decision cost the M113 stamp adds to the delivery tail
//! — the per-kind action set resolution and the localized label render —
//! against the budget-relevant INV-16 bar. Runs with
//! `cargo bench -p braid-platform --bench notification_actions_criterion`.

use braid_platform::{
    AlertKind, NotificationAction, SnoozePreset, notification_actions, render_action_label,
};
use criterion::{Criterion, criterion_group, criterion_main};

fn bench_action_resolution(c: &mut Criterion) {
    let mut group = c.benchmark_group("notification-actions");

    group.bench_function("actions-per-kind", |b| {
        b.iter(|| {
            for kind in [
                AlertKind::NeedsAttention,
                AlertKind::ZipReady,
                AlertKind::TurnComplete,
                AlertKind::TaskReview,
                AlertKind::PrUpdate,
            ] {
                let actions =
                    notification_actions(kind, 1_800_000, Some("https://chat.example/a.zip"));
                std::hint::black_box(actions);
            }
        });
    });

    let actions = [
        NotificationAction::Focus,
        NotificationAction::Mute {
            duration_ms: 1_800_000,
        },
        NotificationAction::Snooze {
            preset: SnoozePreset::TenMinutes,
        },
        NotificationAction::Snooze {
            preset: SnoozePreset::Tomorrow,
        },
        NotificationAction::OpenDiff,
        NotificationAction::OpenPr {
            url: "https://github.com/a/b/pull/7".to_string(),
        },
        NotificationAction::ApplyArtifact {
            artifact_id: "https://chat.example/a.zip".to_string(),
        },
    ];
    group.bench_function("labels-en", |b| {
        b.iter(|| {
            for action in &actions {
                std::hint::black_box(render_action_label(action, "en"));
            }
        });
    });

    group.finish();
}

criterion_group!(benches, bench_action_resolution);
criterion_main!(benches);
