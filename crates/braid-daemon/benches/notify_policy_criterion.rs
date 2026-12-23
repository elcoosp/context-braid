//! Criterion notification-policy bench (M110 T2, `docs/milestones/M110.md`):
//! the pure policy evaluation over a realistic policy set — scope ladder
//! with conditions, digest and rate-limit gates — plus the config synthesis
//! path every burst pays. Runs with
//! `cargo bench -p braid-daemon --bench notify_policy_criterion`.

use braid_daemon::notify_policy::kind_of;
use braid_model::config::NotificationsConfig;
use braid_model::notify_policy::{
    NotificationKind, NotificationPolicy, PolicyAction, PolicyConditions, PolicyContext,
    PolicyScope, QuietHours, evaluate,
};
use braid_platform::AlertKind;
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::LazyLock;

/// A realistic policy set: the legacy global fallback plus per-repo,
/// per-platform and per-session overrides with conditions and gates.
static POLICIES: LazyLock<Vec<NotificationPolicy>> = LazyLock::new(|| {
    let mut policies = vec![
        NotificationPolicy {
            id: "global".to_string(),
            scope: PolicyScope::Global,
            kinds: None,
            conditions: PolicyConditions {
                focused: Some(false),
                ..PolicyConditions::default()
            },
            actions: vec![PolicyAction::Banner, PolicyAction::Sound],
            digest: None,
            rate_limit: Some(braid_model::notify_policy::RateLimit {
                max_per_window: 30,
                window_ms: 60_000,
            }),
            escalation: None,
            sound: None,
            enabled: true,
        },
        NotificationPolicy {
            id: "repo-braid".to_string(),
            scope: PolicyScope::Repo("braid".to_string()),
            kinds: None,
            conditions: PolicyConditions::default(),
            actions: vec![
                PolicyAction::Banner,
                PolicyAction::Sound,
                PolicyAction::Badge,
            ],
            digest: None,
            rate_limit: None,
            escalation: Some(braid_model::notify_policy::Escalation {
                after_ms: 300_000,
                add_actions: vec![PolicyAction::Sound],
                max_rounds: 3,
            }),
            sound: None,
            enabled: true,
        },
        NotificationPolicy {
            id: "platform-chrome-quiet".to_string(),
            scope: PolicyScope::Platform("chrome".to_string()),
            kinds: Some(vec![
                NotificationKind::ZipReady,
                NotificationKind::TurnComplete,
            ]),
            conditions: PolicyConditions {
                quiet_hours: Some(QuietHours {
                    start_minute: 22 * 60,
                    end_minute: 7 * 60,
                }),
                ..PolicyConditions::default()
            },
            actions: vec![PolicyAction::Digest],
            digest: Some(braid_model::notify_policy::DigestWindow { every_ms: 300_000 }),
            rate_limit: None,
            escalation: None,
            sound: None,
            enabled: true,
        },
        NotificationPolicy {
            id: "session-s1".to_string(),
            scope: PolicyScope::Session("s1".to_string()),
            kinds: None,
            conditions: PolicyConditions::default(),
            actions: vec![PolicyAction::Banner],
            digest: None,
            rate_limit: None,
            escalation: None,
            sound: None,
            enabled: true,
        },
    ];
    for repo in ["acme-api", "widgets", "infra", "docs-site"] {
        policies.push(NotificationPolicy {
            id: format!("repo-{repo}"),
            scope: PolicyScope::Repo(repo.to_string()),
            kinds: None,
            conditions: PolicyConditions::default(),
            actions: vec![PolicyAction::Banner],
            digest: None,
            rate_limit: None,
            escalation: None,
            sound: None,
            enabled: true,
        });
    }
    policies
});

/// The burst-shaped context: one decision per alert kind over the session
/// the sync path resolves.
fn context(kind: NotificationKind, now_ms: u64) -> PolicyContext {
    PolicyContext {
        kind,
        repo: "braid".to_string(),
        project: String::new(),
        platform_id: "chrome".to_string(),
        session_id: "s1".to_string(),
        focused_visible: false,
        occluded: false,
        focus_mode: false,
        low_power: false,
        minute_of_day: 600,
        now_ms,
        muted_until_ms: None,
        recent_notify_ms: (0..20).map(|i| now_ms - i * 1_000).collect(),
        active_since_ms: Some(now_ms.saturating_sub(400_000)),
        escalation_round: 0,
    }
}

fn evaluate_policy_set(c: &mut Criterion) {
    let mut group = c.benchmark_group("notify_policy");
    group.bench_function("evaluate/kind-ladder", |b| {
        let kinds = [
            NotificationKind::NeedsAttention,
            NotificationKind::TurnComplete,
            NotificationKind::ZipReady,
            NotificationKind::Ci,
            NotificationKind::Pr,
            NotificationKind::Artifact,
        ];
        b.iter(|| {
            for (step, kind) in kinds.iter().enumerate() {
                let ctx = context(*kind, 1_800_000_000_000 + u64::try_from(step).unwrap_or(0));
                let decision =
                    std::hint::black_box(evaluate(std::hint::black_box(&POLICIES), &ctx));
                std::hint::black_box(decision);
            }
        });
    });
    group.bench_function("config-synthesis", |b| {
        let config = NotificationsConfig::default();
        b.iter(|| {
            let policies = std::hint::black_box(config.effective_policies());
            std::hint::black_box(policies);
        });
    });
    group.bench_function("kind-mapping", |b| {
        let alerts = [
            AlertKind::NeedsAttention,
            AlertKind::ZipReady,
            AlertKind::TurnComplete,
            AlertKind::CiFailed,
            AlertKind::PrUpdate,
            AlertKind::DropInboxZip,
        ];
        b.iter(|| {
            for alert in alerts {
                std::hint::black_box(kind_of(alert));
            }
        });
    });
    group.finish();
}

criterion_group!(benches, evaluate_policy_set);
criterion_main!(benches);
