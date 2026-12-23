//! M186 — Insights dashboard and weekly digest
//! (`docs/milestones/M186.md`): honest, local-only insights over the M185
//! analytics store, the Monday-morning digest and its notification-policy
//! gate.
//!
//! The failing tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** Insights computed only from the local analytics store;
//! > numbers match raw exports in tests.
//! > **A2.** Digest respects notification policies.
//!
//! Scope note (per the milestone protocol's split rule): the dashboard
//! view and T3's native Charts render in the macOS app, which is not in
//! this repository — the daemon side ships the report engine, the
//! chart-ready series and the policy-gated digest delivery. "Streaks /
//! context switches / review latency" need event-level history the
//! session-level M185 store does not retain (M186.x follow-up).

use braid_daemon::analytics::AnalyticsCollector;
use braid_daemon::insights::{
    DigestGate, DigestGateDecision, digest_decision, digest_payload, report_from_collector,
};
use braid_model::analytics::{AnalyticsConfig, AnalyticsRecord};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_model::insights::{
    DigestSchedule, InsightSuggestionKind, SessionFacts, WindowKind, build_report, digest_due,
    next_digest_due_ms, suggestions, window_bounds_ms,
};
use braid_model::notify_policy::{
    NotificationKind, NotificationPolicy, PolicyAction, PolicyConditions, PolicyScope, QuietHours,
};
use std::collections::{BTreeMap, HashMap};

// 2026-01-05 is a Monday; the fixed clock keeps every bound deterministic.
const MON_MS: u64 = 1_767_571_200_000;
const NEXT_MON_MS: u64 = 1_768_176_000_000;
const PREV_MON_MS: u64 = 1_766_966_400_000;
const JAN1_MS: u64 = 1_767_225_600_000;
const FEB1_MS: u64 = 1_769_904_000_000;
// Wednesday of the test week, 12:00 UTC.
const WED_MS: u64 = MON_MS + 2 * 86_400_000 + 12 * 3_600_000;

/// A collector with two in-week sessions and one from the previous week.
/// `s1` = web:zai (repo `braid`), `s2` = cli:codex (repo `other`),
/// `s3` = web:zai (last week, outside the window).
fn collector() -> AnalyticsCollector {
    let c = AnalyticsCollector::new(AnalyticsConfig::enabled());
    // s1: two turns (1000 ms, 3000 ms), one attention, one artifact in+applied, one CI pass.
    c.ingest(&Event::new(
        EventKind::SessionStarted,
        EventSubject::session("web:zai|s1"),
        MON_MS + 3_600_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::turn("web:zai|s1"),
        MON_MS + 3_600_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnCompleted,
        EventSubject::turn("web:zai|s1"),
        MON_MS + 3_600_000 + 1_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::turn("web:zai|s1"),
        MON_MS + 7_200_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnCompleted,
        EventSubject::turn("web:zai|s1"),
        MON_MS + 7_200_000 + 3_000,
    ));
    c.ingest(&Event::new(
        EventKind::NeedsAttention,
        EventSubject::session("web:zai|s1"),
        MON_MS + 10_800_000,
    ));
    c.ingest(&Event::new(
        EventKind::ArtifactReceived,
        EventSubject::session("web:zai|s1"),
        MON_MS + 14_400_000,
    ));
    c.ingest(&Event::new(
        EventKind::ArtifactApplied,
        EventSubject::session("web:zai|s1"),
        MON_MS + 15_400_000,
    ));
    c.ingest(&Event::new(
        EventKind::CiPassed,
        EventSubject::session("web:zai|s1"),
        MON_MS + 16_400_000,
    ));
    // s2: two turns (500 ms each), two attentions, one artifact received (never applied), one CI failure.
    c.ingest(&Event::new(
        EventKind::SessionStarted,
        EventSubject::session("cli:codex|s2"),
        MON_MS + 5_400_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::turn("cli:codex|s2"),
        MON_MS + 5_400_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnCompleted,
        EventSubject::turn("cli:codex|s2"),
        MON_MS + 5_400_000 + 500,
    ));
    c.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::turn("cli:codex|s2"),
        MON_MS + 6_400_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnCompleted,
        EventSubject::turn("cli:codex|s2"),
        MON_MS + 6_400_000 + 500,
    ));
    c.ingest(&Event::new(
        EventKind::NeedsAttention,
        EventSubject::session("cli:codex|s2"),
        MON_MS + 9_000_000,
    ));
    c.ingest(&Event::new(
        EventKind::NeedsAttention,
        EventSubject::session("cli:codex|s2"),
        MON_MS + 9_100_000,
    ));
    c.ingest(&Event::new(
        EventKind::ArtifactReceived,
        EventSubject::session("cli:codex|s2"),
        MON_MS + 12_400_000,
    ));
    c.ingest(&Event::new(
        EventKind::CiFailed,
        EventSubject::session("cli:codex|s2"),
        MON_MS + 13_400_000,
    ));
    // s3: last week — outside every window under test.
    c.ingest(&Event::new(
        EventKind::SessionStarted,
        EventSubject::session("web:zai|s3"),
        PREV_MON_MS + 3_600_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::turn("web:zai|s3"),
        PREV_MON_MS + 3_600_000,
    ));
    c.ingest(&Event::new(
        EventKind::TurnCompleted,
        EventSubject::turn("web:zai|s3"),
        PREV_MON_MS + 3_600_000 + 9_000,
    ));
    c
}

fn facts() -> BTreeMap<String, SessionFacts> {
    let mut facts = BTreeMap::new();
    facts.insert(
        "web:zai|s1".to_string(),
        SessionFacts {
            repo: Some("braid".to_string()),
            platform: Some("zai".to_string()),
        },
    );
    facts.insert(
        "cli:codex|s2".to_string(),
        SessionFacts {
            repo: Some("other".to_string()),
            platform: Some("codex".to_string()),
        },
    );
    facts.insert(
        "web:zai|s3".to_string(),
        SessionFacts {
            repo: Some("braid".to_string()),
            platform: Some("zai".to_string()),
        },
    );
    facts
}

#[test]
fn window_bounds_are_monday_and_month_start() {
    // T1: "Dashboard (week/month)" — the week starts Monday 00:00 UTC.
    let (start, end) = window_bounds_ms(WED_MS, WindowKind::Week);
    assert_eq!((start, end), (MON_MS, NEXT_MON_MS));
    let (start, end) = window_bounds_ms(WED_MS, WindowKind::Month);
    assert_eq!((start, end), (JAN1_MS, FEB1_MS));
}

#[test]
fn insights_match_the_raw_export() {
    // A1: "Insights computed only from the local analytics store; numbers
    // match raw exports in tests." Every report total equals the sum of the
    // corresponding export_csv column over the sessions the window covers.
    let c = collector();
    let report = report_from_collector(&c, &facts(), WED_MS, WindowKind::Week);
    assert_eq!(report.kind, WindowKind::Week);
    assert_eq!(report.sessions_active, 2, "s3 is last week, out of window");

    let mut csv_turns = 0u64;
    let mut csv_duration = 0u64;
    let mut csv_attention = 0u64;
    let mut csv_received = 0u64;
    let mut csv_applied = 0u64;
    let mut csv_ci_failed = 0u64;
    let mut csv_ci_passed = 0u64;
    for row in c.export_csv().unwrap_or_default().lines().skip(1) {
        let cols: Vec<&str> = row.split(',').collect();
        if cols.len() < 10 {
            continue;
        }
        // A session is in-window when its activity overlaps [start, end).
        let started: u64 = cols[8].parse().unwrap_or(0);
        let last: u64 = cols[9].parse().unwrap_or(0);
        if last < MON_MS || started >= NEXT_MON_MS {
            continue;
        }
        csv_turns += cols[1].parse::<u64>().unwrap_or(0);
        csv_duration += cols[2].parse::<u64>().unwrap_or(0);
        csv_attention += cols[3].parse::<u64>().unwrap_or(0);
        csv_received += cols[4].parse::<u64>().unwrap_or(0);
        csv_applied += cols[5].parse::<u64>().unwrap_or(0);
        csv_ci_failed += cols[6].parse::<u64>().unwrap_or(0);
        csv_ci_passed += cols[7].parse::<u64>().unwrap_or(0);
    }
    assert_eq!(
        report.totals.turns, csv_turns,
        "turn counts match the export"
    );
    assert_eq!(report.totals.total_turn_duration_ms, csv_duration);
    assert_eq!(report.totals.needs_attention, csv_attention);
    assert_eq!(report.totals.artifacts_received, csv_received);
    assert_eq!(report.totals.artifacts_applied, csv_applied);
    assert_eq!(report.totals.ci_failures, csv_ci_failed);
    assert_eq!(report.totals.ci_passes, csv_ci_passed);
    assert_eq!(report.totals.turns, 4);
    assert_eq!(report.totals.needs_attention, 3);
}

#[test]
fn breakdowns_by_agent_repo_and_platform() {
    // T1: "per-agent/platform/repo breakdowns" — agent parses from the M72
    // session grammar; repo/platform ride the store facts.
    let c = collector();
    let report = report_from_collector(&c, &facts(), WED_MS, WindowKind::Week);
    assert_eq!(report.per_agent.get("zai").map(|t| t.turns), Some(2));
    assert_eq!(report.per_agent.get("codex").map(|t| t.turns), Some(2));
    assert_eq!(report.per_repo.get("braid").map(|t| t.turns), Some(2));
    assert_eq!(
        report.per_repo.get("other").map(|t| t.needs_attention),
        Some(2)
    );
    assert_eq!(report.per_platform.get("zai").map(|t| t.turns), Some(2));
    assert_eq!(
        report.per_platform.get("codex").map(|t| t.needs_attention),
        Some(2)
    );
}

#[test]
fn suggestions_fire_on_thresholds() {
    // T2: "Actionable suggestions" — the parallelize-across-worktrees rule
    // fires at a ≥ 40 % attention share concentrated on one platform.
    let c = collector();
    let report = report_from_collector(&c, &facts(), WED_MS, WindowKind::Week);
    // 3 attention events over 4 turns = 75 %.
    let kinds: Vec<InsightSuggestionKind> = suggestions(&report).iter().map(|s| s.kind).collect();
    assert!(
        kinds.contains(&InsightSuggestionKind::ParallelizeWorktrees),
        "75 % share must fire"
    );
    let evaluated = suggestions(&report);
    let parallel = evaluated
        .iter()
        .find(|s| s.kind == InsightSuggestionKind::ParallelizeWorktrees);
    assert_eq!(
        parallel.and_then(|s| s.platform.clone()),
        Some("codex".to_string())
    );
    assert_eq!(parallel.map(|s| s.attention_share_pct), Some(75));
    // The review-backlog rule: 2 received, 1 applied.
    assert!(kinds.contains(&InsightSuggestionKind::ReviewBacklog));
    // The CI rule: 1 failure, 1 pass → not fired (failures must exceed passes).
    assert!(!kinds.contains(&InsightSuggestionKind::CiAttention));

    // Below the threshold nothing fires.
    let empty_records: Vec<AnalyticsRecord> = Vec::new();
    let no_facts = BTreeMap::new();
    let quiet = build_report(&empty_records, &no_facts, WED_MS, WindowKind::Week);
    assert!(suggestions(&quiet).is_empty());
}

#[test]
fn digest_is_due_monday_morning_once_per_week() {
    // T1: "digest notification Monday morning (configurable)" — the
    // schedule resolves to the next Monday at the configured local hour,
    // then fires at most once per week.
    let schedule = DigestSchedule {
        enabled: true,
        local_hour: 8,
        utc_offset_seconds: 0,
    };
    let due = next_digest_due_ms(WED_MS, &schedule);
    // Monday 08:00 UTC of the current week is in the past; the next due is
    // next Monday 08:00.
    assert_eq!(due, NEXT_MON_MS + 8 * 3_600_000);
    // Earlier in the week it is still this Monday 08:00.
    assert_eq!(
        next_digest_due_ms(MON_MS + 3_600_000, &schedule),
        MON_MS + 8 * 3_600_000
    );
    // Fires at the due minute, then not again until the next Monday.
    let last = MON_MS + 8 * 3_600_000;
    assert!(digest_due(MON_MS + 8 * 3_600_000, 0, &schedule));
    assert!(!digest_due(MON_MS + 9 * 3_600_000, last, &schedule));
    assert!(digest_due(NEXT_MON_MS + 8 * 3_600_000, last, &schedule));
}

#[test]
fn digest_respects_notification_policy() {
    // A2: "Digest respects notification policies" — the weekly digest is
    // one more kind the M110 policy engine decides on: quiet hours
    // suppress it, an open policy delivers it, the off switch suppresses
    // it without consulting the policy at all.
    let c = collector();
    let report = report_from_collector(&c, &facts(), WED_MS, WindowKind::Week);
    let open = NotifyFixture::snapshot(vec![]);
    let quiet = NotifyFixture::snapshot_with_quiet_hours(8 * 60, 20 * 60);
    // The actor evaluates the gate at the due instant: Monday 08:00 of
    // the following week (this week's Monday 08:00 already passed).
    let due = NEXT_MON_MS + 8 * 3_600_000;

    match digest_decision(&open, &DigestGate::enabled(0), due) {
        DigestGateDecision::Deliver { due_ms, .. } => assert_eq!(due_ms, due),
        DigestGateDecision::Suppress { reason } => {
            panic!("open policy must deliver, got suppress: {reason}")
        }
    }
    match digest_decision(&quiet, &DigestGate::enabled(0), due) {
        DigestGateDecision::Suppress { reason } => assert_eq!(reason, "quiet_hours"),
        DigestGateDecision::Deliver { .. } => panic!("quiet hours must suppress"),
    }
    assert!(
        matches!(
            digest_decision(&open, &DigestGate::disabled(), WED_MS),
            DigestGateDecision::Suppress { .. }
        ),
        "the off switch suppresses without consulting the policy"
    );
    // The copy carries the week's numbers, localized.
    let payload = digest_payload(&report);
    assert!(
        payload.title.contains('4'),
        "title carries the turn count: {}",
        payload.title
    );
    assert!(!payload.body.is_empty());
}

/// Thin fixtures around the daemon's notify-policy snapshot seam.
struct NotifyFixture;

impl NotifyFixture {
    fn snapshot(policies: Vec<NotificationPolicy>) -> braid_daemon::notify_policy::NotifyGate {
        let config = braid_model::config::NotificationsConfig {
            policies,
            ..braid_model::config::NotificationsConfig::default()
        };
        braid_daemon::notify_policy::NotifyGate::from_snapshot(&config, WED_MS, 0, &HashMap::new())
    }

    fn snapshot_with_quiet_hours(
        start_minute: u16,
        end_minute: u16,
    ) -> braid_daemon::notify_policy::NotifyGate {
        let policy = NotificationPolicy {
            id: "quiet".to_string(),
            scope: PolicyScope::Global,
            kinds: None,
            conditions: PolicyConditions {
                quiet_hours: Some(QuietHours {
                    start_minute,
                    end_minute,
                }),
                ..PolicyConditions::default()
            },
            actions: vec![PolicyAction::Banner],
            digest: None,
            rate_limit: None,
            escalation: None,
            sound: None,
            enabled: true,
        };
        Self::snapshot(vec![policy])
    }
}

/// The digest kind participates in the policy vocabulary (A2).
#[test]
fn digest_kind_is_a_notification_kind() {
    assert_eq!(NotificationKind::Digest.as_str(), "digest");
    assert_eq!(
        NotificationKind::parse("digest"),
        Some(NotificationKind::Digest)
    );
}
