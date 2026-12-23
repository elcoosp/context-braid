//! The M110 notification policy gate demo (`docs/milestones/M110.md` T2):
//! one policy set decides what notifies, when, how and where — the demo
//! builds an explicit policy set, evaluates a burst of contexts through
//! the pure engine and prints every explainable decision (notify /
//! digest / suppress with its recorded reason), then shows the legacy
//! migration: a default config synthesizes the behaviour-preserving
//! global policy. Run with
//! `cargo run -p braid-daemon --example notify_policy_demo`.

use braid_model::config::NotificationsConfig;
use braid_model::notify_policy::{
    DigestWindow, NotificationKind, NotificationPolicy, PolicyAction, PolicyConditions,
    PolicyContext, PolicyScope, QuietHours, evaluate,
};

fn main() {
    let policies = vec![
        NotificationPolicy {
            id: "work-hours-banner".to_string(),
            scope: PolicyScope::Global,
            kinds: None,
            conditions: PolicyConditions {
                focused: Some(false),
                quiet_hours: Some(QuietHours {
                    start_minute: 22 * 60,
                    end_minute: 7 * 60,
                }),
                ..PolicyConditions::default()
            },
            actions: vec![PolicyAction::Banner, PolicyAction::Sound],
            digest: None,
            rate_limit: None,
            escalation: None,
            sound: None,
            enabled: true,
        },
        NotificationPolicy {
            id: "zip-digest".to_string(),
            scope: PolicyScope::Repo("braid".to_string()),
            kinds: Some(vec![NotificationKind::ZipReady]),
            conditions: PolicyConditions::default(),
            actions: vec![PolicyAction::Digest],
            digest: Some(DigestWindow {
                every_ms: 5 * 60 * 1000,
            }),
            rate_limit: None,
            escalation: None,
            sound: None,
            enabled: true,
        },
        NotificationPolicy {
            id: "ci-escalate".to_string(),
            scope: PolicyScope::Repo("braid".to_string()),
            kinds: Some(vec![NotificationKind::Ci]),
            conditions: PolicyConditions::default(),
            actions: vec![PolicyAction::Banner],
            digest: None,
            rate_limit: None,
            escalation: Some(braid_model::notify_policy::Escalation {
                after_ms: 10 * 60 * 1000,
                add_actions: vec![PolicyAction::Sound, PolicyAction::Badge],
                max_rounds: 3,
            }),
            sound: None,
            enabled: true,
        },
    ];

    let scenarios = [
        (
            "attention, unfocused, 10:00",
            scenario(
                NotificationKind::NeedsAttention,
                false,
                600,
                0,
                None,
                0,
                "braid",
            ),
        ),
        (
            "attention, focused tab, 10:00",
            scenario(
                NotificationKind::NeedsAttention,
                true,
                600,
                0,
                None,
                0,
                "braid",
            ),
        ),
        (
            "zip ready, 10:00",
            scenario(NotificationKind::ZipReady, false, 600, 0, None, 0, "braid"),
        ),
        (
            "zip ready, 23:30 (quiet hours)",
            scenario(
                NotificationKind::ZipReady,
                false,
                23 * 60 + 30,
                0,
                None,
                0,
                "widgets",
            ),
        ),
        (
            "ci failure, unacked 20 min",
            scenario(
                NotificationKind::Ci,
                false,
                600,
                20 * 60 * 1000,
                Some(0),
                0,
                "braid",
            ),
        ),
        (
            "ci failure, unacked 20 min, round 3 (cap)",
            scenario(
                NotificationKind::Ci,
                false,
                600,
                20 * 60 * 1000,
                Some(0),
                3,
                "braid",
            ),
        ),
    ];

    println!("M110 notification policy decisions\n");
    for (name, ctx) in scenarios {
        let decision = evaluate(&policies, &ctx);
        println!("{name:38} → {decision:?}");
    }

    // The T4 migration: a config file without `[notifications.policies]`
    // synthesizes the legacy global policy — behaviour-preserving.
    let legacy = NotificationsConfig::default().effective_policies();
    println!(
        "\nlegacy migration: {} synthesized policy ({}), focused-tab suppression = {}",
        legacy.len(),
        legacy[0].id,
        legacy[0]
            .conditions
            .focused
            .map_or_else(String::new, |want| want.to_string()),
    );
}

/// Builds one demo context; `active`/`round` feed the escalation gate.
/// The `repo` picks the winning scope — `"widgets"` has no repo-scoped
/// policy, so the global quiet-hours gate decides.
fn scenario(
    kind: NotificationKind,
    focused: bool,
    minute_of_day: u16,
    unacked_for_ms: u64,
    active_since: Option<u64>,
    round: u32,
    repo: &str,
) -> PolicyContext {
    PolicyContext {
        kind,
        repo: repo.to_string(),
        project: String::new(),
        platform_id: "chrome".to_string(),
        session_id: "s1".to_string(),
        focused_visible: focused,
        occluded: false,
        focus_mode: false,
        low_power: false,
        minute_of_day,
        now_ms: 1_800_000_000_000,
        muted_until_ms: None,
        recent_notify_ms: Vec::new(),
        active_since_ms: active_since.map(|since| 1_800_000_000_000 - unacked_for_ms + since),
        escalation_round: round,
    }
}
