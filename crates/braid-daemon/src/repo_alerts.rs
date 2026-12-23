//! The repository-level alert seam (M75 T3 + M76 T3, `docs/milestones/`):
//! the exactly-once notification rules for forge events, extracted from
//! `state.rs` so both the CI-failure rule (M75) and the PR-event rules
//! (M76) share one dedup contract. Pure logic + the injected
//! [`Notifier`](braid_platform::Notifier) — no shared mutable state, so
//! `assemble_dashboard` keeps calling it from the blocking assembly path.
//!
//! Invariants carried here:
//! - **INV-14 (exactly-once)** — one notification per event id for as long
//!   as the entry lives; the id is stable per event (`ci:{repo}:{branch}:
//!   {head}` / the M76 `pr:{n}:{kind}` family).
//! - **INV-13 (bounded)** — past the cap the whole set resets: the worst
//!   case is a re-notification of an old event, never a lost one.
//! - **Mute respect** — a muted repository never notifies.

use braid_model::{BranchCiPayload, CiRunPayload, PrEventPayload};
use braid_platform::{AlertKind, NotificationPayload, Notifier};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// The exactly-once set cap (INV-13).
const DEDUP_CAP: usize = 256;

/// The shared seen-set keyed by fully-qualified event ids.
fn dedup_set() -> &'static Mutex<HashSet<String>> {
    static DEDUP: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    DEDUP.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Returns true exactly once per `(repo, event_key)` for as long as the
/// entry lives (INV-14); a poisoned lock stays silent rather than spamming.
fn dedup_first(repo: &str, event_key: &str) -> bool {
    let Ok(mut guard) = dedup_set().lock() else {
        return false;
    };
    if guard.len() > DEDUP_CAP {
        guard.clear(); // INV-13: bounded set, full reset is safe
    }
    guard.insert(format!("{repo}\u{1f}{event_key}"))
}

/// The M75 T3 exactly-once key: one CI-failure notification per
/// `(repo, branch, head_sha)`.
#[must_use]
pub fn ci_failure_dedup_first(repo: &str, branch: &str, head_sha: &str) -> bool {
    dedup_first(repo, &format!("ci:{branch}:{head_sha}"))
}

/// The M76 A2 exactly-once key: one PR notification per `(repo, event id)`
/// — the plan's "Notifications dedupe per PR event id" verbatim.
#[must_use]
pub fn pr_event_dedup_first(repo: &str, event_id: &str) -> bool {
    dedup_first(repo, event_id)
}

/// Raises the M75 T3 CI-failure notification when the M110 policy gate
/// allows it (mute windows, quiet hours, scope/kind policies — the forge
/// events decide as `ci` kinds) and the `(repo, branch, head)` triple was
/// not yet notified.
pub fn notify_ci_failure(
    platform: &dyn Notifier,
    gate: &crate::notify_policy::NotifyGate,
    repo_name: &str,
    ci: &BranchCiPayload,
) {
    if ci.state != "failure" {
        return;
    }
    if !gate_allows(
        gate,
        braid_model::notify_policy::NotificationKind::Ci,
        repo_name,
        "notify_ci_failure",
    ) {
        return;
    }
    if !ci_failure_dedup_first(repo_name, &ci.branch, &ci.head_sha) {
        return;
    }
    platform.notify(&NotificationPayload {
        repo_name: repo_name.to_string(),
        browser: "github".into(),
        window_id: 0,
        tab_id: 0,
        url: ci
            .failing_checks
            .first()
            .map_or_else(String::new, |check| check.url.clone()),
        kind: AlertKind::CiFailed,
        raw_title: format!("CI failed on {}", ci.branch),
        ..NotificationPayload::default()
    });
}

/// The shared gate consult for the forge paths: a `Notify` decision whose
/// actions carry the banner lets the notification through; suppress and
/// digest-hold decisions log their recorded reason (A1).
fn gate_allows(
    gate: &crate::notify_policy::NotifyGate,
    kind: braid_model::notify_policy::NotificationKind,
    repo_name: &str,
    site: &str,
) -> bool {
    let out = gate.decide(kind, repo_name, "github", "", false, false);
    match &out {
        braid_model::notify_policy::Decision::Notify { actions, .. }
            if actions.contains(&braid_model::notify_policy::PolicyAction::Banner) =>
        {
            true
        }
        _ => {
            tracing::debug!(
                site,
                repo = %repo_name,
                reason = %crate::notify_policy::reason_of(&out),
                "forge notification held by the notification policy"
            );
            false
        }
    }
}

/// Raises one notification per unseen M76 T3 PR event (review requested /
/// approved / changes requested / merged), deduplicated per PR event id
/// (A2) and policy-gated while the repository is muted or a scope/kind
/// policy holds it.
pub fn notify_pr_events(
    platform: &dyn Notifier,
    gate: &crate::notify_policy::NotifyGate,
    repo_name: &str,
    events: &[PrEventPayload],
) {
    if !gate_allows(
        gate,
        braid_model::notify_policy::NotificationKind::Pr,
        repo_name,
        "notify_pr_events",
    ) {
        return;
    }
    for event in events {
        if !pr_event_dedup_first(repo_name, &event.id) {
            continue;
        }
        platform.notify(&NotificationPayload {
            repo_name: repo_name.to_string(),
            browser: "github".into(),
            window_id: 0,
            tab_id: 0,
            url: event.url.clone(),
            kind: AlertKind::PrUpdate,
            raw_title: format!("PR #{} {}", event.number, event.kind),
            ..NotificationPayload::default()
        });
    }
}

/// Raises one notification per unseen M81 workflow-run event (A1: "A
/// failing run produces exactly one notification with the failing job
/// names" — the dedup key is the event's stable `ci:{run}:{conclusion}`
/// id, INV-14), silenced while the repository is muted. The failure
/// notification carries the failing job names in the copy (T2) and
/// deep-links to the first failed job; the success notification links to
/// the run ("Open run").
pub fn notify_ci_run_events(
    platform: &dyn Notifier,
    gate: &crate::notify_policy::NotifyGate,
    repo_name: &str,
    events: &[CiRunPayload],
) {
    if !gate_allows(
        gate,
        braid_model::notify_policy::NotificationKind::Ci,
        repo_name,
        "notify_ci_run_events",
    ) {
        return;
    }
    for event in events {
        if !dedup_first(repo_name, &event.id) {
            continue;
        }
        let failed = event.kind == "ci.failed";
        platform.notify(&NotificationPayload {
            repo_name: repo_name.to_string(),
            browser: "github".into(),
            window_id: 0,
            tab_id: 0,
            url: event
                .failing_jobs
                .first()
                .map_or_else(|| event.url.clone(), |job| job.url.clone()),
            kind: if failed {
                AlertKind::CiFailed
            } else {
                AlertKind::CiSucceeded
            },
            raw_title: if failed {
                format!("CI failed on {} — {}", event.branch, event.summary)
            } else {
                format!("CI passed on {}", event.branch)
            },
            ..NotificationPayload::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{ci_failure_dedup_first, notify_pr_events, pr_event_dedup_first};
    use braid_model::PrEventPayload;
    use braid_platform::{AlertKind, FakePlatform};

    /// INV-14: the same key answers true once, a fresh key always answers.
    #[test]
    fn dedup_answers_true_exactly_once() {
        assert!(ci_failure_dedup_first("alpha", "main", "abc123"));
        assert!(!ci_failure_dedup_first("alpha", "main", "abc123"));
        assert!(
            ci_failure_dedup_first("alpha", "main", "def456"),
            "a new head re-arms"
        );
        assert!(pr_event_dedup_first("alpha", "pr:12:merged"));
        assert!(!pr_event_dedup_first("alpha", "pr:12:merged"));
    }

    /// M76 A2: unseen events notify, seen ids stay silent, muted repos
    /// never notify — and the deep link rides the payload URL.
    #[test]
    fn pr_events_notify_once_with_the_deep_link() {
        let fake = FakePlatform::new();
        let event = PrEventPayload {
            id: "pr:12:approved".into(),
            kind: "approved".into(),
            number: 12,
            url: "https://github.com/acme/widgets/pull/12".into(),
        };
        let gate = crate::notify_policy::NotifyGate::unrestricted(1_000);
        notify_pr_events(
            fake.notifier.as_ref(),
            &gate,
            "alpha",
            std::slice::from_ref(&event),
        );
        notify_pr_events(fake.notifier.as_ref(), &gate, "alpha", &[event]);
        let sent = fake.notifier.recorded();
        assert_eq!(sent.len(), 1, "the duplicate id never re-notifies");
        assert_eq!(sent[0].kind, AlertKind::PrUpdate);
        assert_eq!(sent[0].url, "https://github.com/acme/widgets/pull/12");

        let muted = FakePlatform::new();
        let event = PrEventPayload {
            id: "pr:13:merged".into(),
            kind: "merged".into(),
            number: 13,
            url: String::new(),
        };
        let gate = crate::notify_policy::NotifyGate::from_snapshot(
            &braid_model::config::NotificationsConfig::default(),
            1_000,
            0,
            &std::collections::HashMap::from([("alpha".to_string(), 9_000_u64)]),
        );
        notify_pr_events(muted.notifier.as_ref(), &gate, "alpha", &[event]);
        assert!(muted.notifier.recorded().is_empty(), "muted stays silent");
    }

    /// **M81 A1** (the plan-pinning test): "A failing run produces exactly
    /// one notification with the failing job names." The failure event
    /// notifies once (the repeat id stays silent), the copy carries the
    /// failing job names and deep-links to the first failed job; the
    /// success sibling uses the M81 T2 `CiSucceeded` kind and links to the
    /// run.
    #[test]
    fn ci_run_events_notify_once_with_the_failing_job_names() {
        use super::notify_ci_run_events;
        use braid_model::{CiRunJobPayload, CiRunPayload};

        let fake = FakePlatform::new();
        let failure = CiRunPayload {
            id: "ci:9001:failure".into(),
            kind: "ci.failed".into(),
            branch: "feature/x".into(),
            url: "https://github.com/o/r/actions/runs/9001".into(),
            summary: "lint, tests".into(),
            failing_jobs: vec![
                CiRunJobPayload {
                    name: "lint".into(),
                    url: "https://github.com/o/r/jobs/1".into(),
                },
                CiRunJobPayload {
                    name: "tests".into(),
                    url: "https://github.com/o/r/jobs/2".into(),
                },
            ],
        };
        let gate = crate::notify_policy::NotifyGate::unrestricted(1_000);
        notify_ci_run_events(
            fake.notifier.as_ref(),
            &gate,
            "alpha",
            std::slice::from_ref(&failure),
        );
        notify_ci_run_events(fake.notifier.as_ref(), &gate, "alpha", &[failure]);
        let sent = fake.notifier.recorded();
        assert_eq!(sent.len(), 1, "the failing run notifies exactly once");
        assert_eq!(sent[0].kind, AlertKind::CiFailed);
        assert!(
            sent[0].raw_title.contains("lint, tests"),
            "the failing job names ride the notification copy, got: {}",
            sent[0].raw_title
        );
        assert_eq!(sent[0].url, "https://github.com/o/r/jobs/1");

        let green = FakePlatform::new();
        let success = CiRunPayload {
            id: "ci:9002:success".into(),
            kind: "ci.succeeded".into(),
            branch: "main".into(),
            url: "https://github.com/o/r/actions/runs/9002".into(),
            summary: String::new(),
            failing_jobs: Vec::new(),
        };
        let gate = crate::notify_policy::NotifyGate::unrestricted(1_000);
        notify_ci_run_events(green.notifier.as_ref(), &gate, "alpha", &[success]);
        let sent = green.notifier.recorded();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].kind, AlertKind::CiSucceeded);
        assert_eq!(sent[0].url, "https://github.com/o/r/actions/runs/9002");
    }
}
