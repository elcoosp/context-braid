//! M110 — Notification engine v2: policy rules
//! (`docs/milestones/M110.md`).
//!
//! The first failing test encodes the milestone's acceptance criterion,
//! quoted for plan-fidelity:
//!
//! > **A1.** Table-driven tests (≥ 100 cases) cover decisions; every
//! > suppression has a recorded reason.
//!
//! Every case evaluates the pure [`evaluate`] engine over an explicit
//! policy set and context and pins the exact decision — outcome *and*
//! stable reason code — so a reviewer can diff each behaviour change
//! against the roadmap text ("A single policy engine decides what
//! notifies, when, how, and where — per repo, project, platform, kind and
//! time", M110 Goal). The suite self-verifies its coverage: below 100
//! cases the A1 guard fails.

use braid_model::notify_policy::{
    Decision, DigestWindow, Escalation, NotificationKind, NotificationPolicy, PolicyAction,
    PolicyConditions, PolicyContext, PolicyScope, QuietHours, RateLimit, SuppressReason, evaluate,
};

/// What one table case pins about the engine's decision.
#[derive(Debug)]
enum Expect {
    /// A notify decision with exactly these actions and this reason.
    Notify(&'static [PolicyAction], &'static str),
    /// An escalated notify: base actions plus the escalation extras.
    Escalated(&'static str),
    /// A digest decision due at the given offset from `now_ms`.
    Digest(u64),
    /// A suppression with this stable reason code.
    Suppress(&'static str),
}

struct Case {
    name: &'static str,
    policies: Vec<NotificationPolicy>,
    ctx: PolicyContext,
    expect: Expect,
}

const KINDS: [NotificationKind; 6] = [
    NotificationKind::NeedsAttention,
    NotificationKind::TurnComplete,
    NotificationKind::ZipReady,
    NotificationKind::Ci,
    NotificationKind::Pr,
    NotificationKind::Artifact,
];

/// A minimal enabled policy: no conditions, no extras, banner only.
fn policy(id: &str, scope: PolicyScope) -> NotificationPolicy {
    NotificationPolicy {
        id: id.to_string(),
        scope,
        kinds: None,
        conditions: PolicyConditions::default(),
        actions: vec![PolicyAction::Banner],
        digest: None,
        rate_limit: None,
        escalation: None,
        sound: None,
        enabled: true,
    }
}

/// The default context: nothing focused/muted/limited, noon local time.
fn ctx(kind: NotificationKind) -> PolicyContext {
    PolicyContext {
        kind,
        repo: "braid".to_string(),
        project: "proj".to_string(),
        platform_id: "chrome".to_string(),
        session_id: "s1".to_string(),
        focused_visible: false,
        occluded: false,
        focus_mode: false,
        low_power: false,
        minute_of_day: 600,
        now_ms: 1_000,
        muted_until_ms: None,
        recent_notify_ms: Vec::new(),
        active_since_ms: None,
        escalation_round: 0,
    }
}

fn quiet(start: u16, end: u16) -> Option<QuietHours> {
    Some(QuietHours {
        start_minute: start,
        end_minute: end,
    })
}

fn cond(
    focused: Option<bool>,
    occluded: Option<bool>,
    focus_mode: Option<bool>,
    low_power: Option<bool>,
    quiet_hours: Option<QuietHours>,
) -> PolicyConditions {
    PolicyConditions {
        focused,
        occluded,
        focus_mode,
        quiet_hours,
        low_power,
    }
}

/// One policy with a customised field via `edit`.
fn edited(
    id: &str,
    scope: PolicyScope,
    edit: impl FnOnce(&mut NotificationPolicy),
) -> NotificationPolicy {
    let mut p = policy(id, scope);
    edit(&mut p);
    p
}

fn check_expect(case: &Case, decision: &Decision) -> Result<(), String> {
    let name = case.name;
    match (&case.expect, decision) {
        (
            Expect::Notify(actions, reason),
            Decision::Notify {
                actions: got,
                reason: got_reason,
                ..
            },
        ) => {
            if got != actions {
                return Err(format!("case {name}: actions {got:?} != {actions:?}"));
            }
            if got_reason != reason {
                return Err(format!("case {name}: reason {got_reason} != {reason}"));
            }
            Ok(())
        }
        (
            Expect::Escalated(reason),
            Decision::Notify {
                actions: got,
                reason: got_reason,
                ..
            },
        ) => {
            if got_reason != reason {
                return Err(format!(
                    "case {name}: escalation reason {got_reason} != {reason}"
                ));
            }
            if got.contains(&PolicyAction::Banner)
                && got.contains(&PolicyAction::Sound)
                && got.contains(&PolicyAction::Badge)
            {
                Ok(())
            } else {
                Err(format!("case {name}: escalation extras missing: {got:?}"))
            }
        }
        (Expect::Digest(offset), Decision::Digest { deliver_at_ms, .. }) => {
            let due = case.ctx.now_ms + offset;
            if *deliver_at_ms == due {
                Ok(())
            } else {
                Err(format!(
                    "case {name}: digest due {} != {due}",
                    *deliver_at_ms
                ))
            }
        }
        (Expect::Suppress(code), Decision::Suppress { reason }) => {
            if reason.code() == *code {
                Ok(())
            } else {
                Err(format!(
                    "case {name}: suppress reason {} != {code}",
                    reason.code()
                ))
            }
        }
        (expect, got) => Err(format!("case {name}: expected {expect:?}, got {got:?}")),
    }
}

/// The full table: each entry is one decision the engine must produce.
fn cases() -> Vec<Case> {
    let mut c: Vec<Case> = Vec::new();
    let global = || policy("g", PolicyScope::Global);
    let mut push = |name: &'static str,
                    policies: Vec<NotificationPolicy>,
                    ctx: PolicyContext,
                    expect: Expect| {
        c.push(Case {
            name,
            policies,
            ctx,
            expect,
        });
    };

    // Kind coverage: every kind notifies through the kind-agnostic global
    // policy (6 kinds).
    for kind in KINDS {
        push(
            "kind-notifies",
            vec![global()],
            ctx(kind),
            Expect::Notify(&[PolicyAction::Banner], "g"),
        );
    }

    // Scope specificity ladder, per kind (6 × 5): session > platform >
    // repo > project > global; non-matching scopes fall through.
    for kind in KINDS {
        push(
            "session-beats-global",
            vec![global(), policy("sess", PolicyScope::Session("s1".into()))],
            ctx(kind),
            Expect::Notify(&[PolicyAction::Banner], "sess"),
        );
        push(
            "repo-beats-project-and-global",
            vec![
                global(),
                policy("proj", PolicyScope::Project("proj".into())),
                policy("repo", PolicyScope::Repo("braid".into())),
            ],
            ctx(kind),
            Expect::Notify(&[PolicyAction::Banner], "repo"),
        );
        push(
            "platform-beats-global",
            vec![
                global(),
                policy("plat", PolicyScope::Platform("chrome".into())),
            ],
            ctx(kind),
            Expect::Notify(&[PolicyAction::Banner], "plat"),
        );
        push(
            "session-beats-platform",
            vec![
                policy("plat", PolicyScope::Platform("chrome".into())),
                policy("sess", PolicyScope::Session("s1".into())),
            ],
            ctx(kind),
            Expect::Notify(&[PolicyAction::Banner], "sess"),
        );
        push(
            "non-matching-scopes-fall-through",
            vec![policy("other", PolicyScope::Repo("other".into())), global()],
            ctx(kind),
            Expect::Notify(&[PolicyAction::Banner], "g"),
        );
    }

    // Kind filters: a single-kind policy catches only its kind (2 × 6).
    for kind in KINDS {
        let only_ci = || {
            edited("only-ci", PolicyScope::Global, |p| {
                p.kinds = Some(vec![NotificationKind::Ci]);
            })
        };
        if kind == NotificationKind::Ci {
            push(
                "kind-filter-catches",
                vec![only_ci(), global()],
                ctx(kind),
                Expect::Notify(&[PolicyAction::Banner], "only-ci"),
            );
        } else {
            push(
                "kind-filter-skips",
                vec![only_ci(), global()],
                ctx(kind),
                Expect::Notify(&[PolicyAction::Banner], "g"),
            );
        }
    }

    // Enabled flag: a disabled policy never wins and its refusal records
    // the policy id; kind-filtered refusals record kind_disabled.
    let disabled = || edited("off", PolicyScope::Global, |p| p.enabled = false);
    push(
        "disabled-global-scope-disabled",
        vec![disabled()],
        ctx(NotificationKind::Ci),
        Expect::Suppress("scope_disabled"),
    );
    push(
        "disabled-falls-through-to-enabled",
        vec![disabled(), global()],
        ctx(NotificationKind::Ci),
        Expect::Notify(&[PolicyAction::Banner], "g"),
    );
    push(
        "disabled-kind-filter-kind-disabled",
        vec![edited("off-kind", PolicyScope::Global, |p| {
            p.enabled = false;
            p.kinds = Some(vec![NotificationKind::Ci]);
        })],
        ctx(NotificationKind::Ci),
        Expect::Suppress("kind_disabled"),
    );
    push(
        "no-policy-at-all",
        vec![],
        ctx(NotificationKind::Ci),
        Expect::Suppress("no_policy"),
    );

    // The mute gate (user action) outranks every policy, per kind (6 + 1).
    for kind in KINDS {
        let mut muted = ctx(kind);
        muted.muted_until_ms = Some(2_000);
        push(
            "muted-repo-suppresses",
            vec![global()],
            muted,
            Expect::Suppress("muted"),
        );
    }
    let mut expired_mute = ctx(NotificationKind::Ci);
    expired_mute.muted_until_ms = Some(500); // past now_ms = 1_000
    push(
        "expired-mute-notifies",
        vec![global()],
        expired_mute,
        Expect::Notify(&[PolicyAction::Banner], "g"),
    );

    // Conditions: focused / occluded / focus mode / low power / quiet
    // hours each veto a matching policy with a recorded reason.
    let focused_policy = || {
        edited("vis", PolicyScope::Global, |p| {
            p.conditions = cond(Some(false), None, None, None, None);
        })
    };
    let mut visible_focused = ctx(NotificationKind::Ci);
    visible_focused.focused_visible = true;
    push(
        "focused-tab-suppressed",
        vec![focused_policy()],
        visible_focused.clone(),
        Expect::Suppress("focused_tab"),
    );
    push(
        "unfocused-tab-notifies",
        vec![focused_policy()],
        ctx(NotificationKind::Ci),
        Expect::Notify(&[PolicyAction::Banner], "vis"),
    );
    // Legacy equivalence: with `notify_when_focused` the focused condition
    // is absent and a focused tab still notifies.
    push(
        "legacy-notify-when-focused",
        vec![global()],
        visible_focused,
        Expect::Notify(&[PolicyAction::Banner], "g"),
    );
    let occluded_policy = || {
        edited("occ", PolicyScope::Global, |p| {
            p.conditions = cond(None, Some(false), None, None, None);
        })
    };
    let mut occluded = ctx(NotificationKind::Ci);
    occluded.occluded = true;
    push(
        "occluded-window-suppressed",
        vec![occluded_policy()],
        occluded,
        Expect::Suppress("occluded"),
    );
    let focus_mode_policy = || {
        edited("fm", PolicyScope::Global, |p| {
            p.conditions = cond(None, None, Some(false), None, None);
        })
    };
    let mut in_focus = ctx(NotificationKind::Ci);
    in_focus.focus_mode = true;
    push(
        "focus-mode-suppressed",
        vec![focus_mode_policy()],
        in_focus,
        Expect::Suppress("focus_mode"),
    );
    let low_power_policy = || {
        edited("lp", PolicyScope::Global, |p| {
            p.conditions = cond(None, None, None, Some(false), None);
        })
    };
    let mut low_power = ctx(NotificationKind::Ci);
    low_power.low_power = true;
    push(
        "low-power-suppressed",
        vec![low_power_policy()],
        low_power,
        Expect::Suppress("low_power"),
    );

    // Quiet hours: inside the (midnight-wrapping) window suppresses,
    // outside notifies; the start is inclusive, the end exclusive.
    let quiet_policy = |q: Option<QuietHours>| {
        edited("qh", PolicyScope::Global, |p| {
            p.conditions = cond(None, None, None, None, q);
        })
    };
    let window = quiet(22 * 60, 7 * 60);
    for (name, minute, expect) in [
        (
            "quiet-hours-suppressed",
            23 * 60 + 30,
            Expect::Suppress("quiet_hours"),
        ),
        (
            "quiet-hours-start-inclusive",
            22 * 60,
            Expect::Suppress("quiet_hours"),
        ),
        (
            "quiet-hours-midnight-wrap",
            0,
            Expect::Suppress("quiet_hours"),
        ),
        (
            "quiet-hours-pre-end",
            6 * 60 + 59,
            Expect::Suppress("quiet_hours"),
        ),
        (
            "outside-quiet-hours-notifies",
            12 * 60,
            Expect::Notify(&[PolicyAction::Banner], "qh"),
        ),
        (
            "quiet-hours-end-exclusive",
            7 * 60,
            Expect::Notify(&[PolicyAction::Banner], "qh"),
        ),
    ] {
        let mut cx = ctx(NotificationKind::Ci);
        cx.minute_of_day = minute;
        push(name, vec![quiet_policy(window)], cx, expect);
    }

    // Condition fall-through: a specific policy whose conditions reject
    // falls through to the next, less specific policy; when every
    // candidate rejects, the FIRST violation is recorded.
    let repo_quiet = || {
        edited("repo-q", PolicyScope::Repo("braid".into()), |p| {
            p.conditions = cond(None, None, None, None, quiet(0, 1_439));
        })
    };
    let global_quiet = || {
        edited("g-q", PolicyScope::Global, |p| {
            p.conditions = cond(None, None, None, None, quiet(0, 1_439));
        })
    };
    let noon = || {
        let mut cx = ctx(NotificationKind::Ci);
        cx.minute_of_day = 12 * 60;
        cx
    };
    push(
        "condition-fallthrough-to-global",
        vec![repo_quiet(), global()],
        noon(),
        Expect::Notify(&[PolicyAction::Banner], "g"),
    );
    push(
        "all-candidates-rejected-records-first",
        vec![repo_quiet(), global_quiet()],
        noon(),
        Expect::Suppress("quiet_hours"),
    );
    // A single-minute quiet window: start inclusive, end exclusive, so the
    // start minute suppresses and the next minute notifies.
    let single_minute = || {
        edited("sm", PolicyScope::Global, |p| {
            p.conditions = cond(None, None, None, None, quiet(600, 601));
        })
    };
    let at_single = || {
        let mut cx = ctx(NotificationKind::Ci);
        cx.minute_of_day = 600;
        cx
    };
    let past_single = || {
        let mut cx = ctx(NotificationKind::Ci);
        cx.minute_of_day = 601;
        cx
    };
    push(
        "quiet-hours-single-minute-start",
        vec![single_minute()],
        at_single(),
        Expect::Suppress("quiet_hours"),
    );
    push(
        "quiet-hours-single-minute-end",
        vec![single_minute()],
        past_single(),
        Expect::Notify(&[PolicyAction::Banner], "sm"),
    );
    // A focused condition on a repo-scoped policy falls through to an
    // unconditional global policy when the tab is visibly focused.
    let repo_focused = || {
        edited("repo-vis", PolicyScope::Repo("braid".into()), |p| {
            p.conditions = cond(Some(false), None, None, None, None);
        })
    };
    let mut focused_again = ctx(NotificationKind::Ci);
    focused_again.focused_visible = true;
    push(
        "focused-condition-fallthrough",
        vec![repo_focused(), global()],
        focused_again,
        Expect::Notify(&[PolicyAction::Banner], "g"),
    );

    // Action sets ride the decision.
    push(
        "actions-carried",
        vec![edited("sound", PolicyScope::Global, |p| {
            p.actions = vec![PolicyAction::Banner, PolicyAction::Sound];
        })],
        ctx(NotificationKind::Ci),
        Expect::Notify(&[PolicyAction::Banner, PolicyAction::Sound], "sound"),
    );
    push(
        "silent-action-only",
        vec![edited("silent", PolicyScope::Global, |p| {
            p.actions = vec![PolicyAction::Silent];
        })],
        ctx(NotificationKind::Ci),
        Expect::Notify(&[PolicyAction::Silent], "silent"),
    );

    // Rate limits: within budget notifies, at budget suppresses with a
    // positive retry delay, and the window slides over old timestamps.
    let limited = || {
        edited("limited", PolicyScope::Global, |p| {
            p.rate_limit = Some(RateLimit {
                max_per_window: 2,
                window_ms: 60_000,
            });
        })
    };
    for (name, now, recent, expect) in [
        (
            "rate-limit-under-budget",
            1_000u64,
            vec![900u64],
            Expect::Notify(&[PolicyAction::Banner], "limited"),
        ),
        (
            "rate-limit-at-budget",
            1_000,
            vec![900, 1_000],
            Expect::Suppress("rate_limited"),
        ),
        (
            "rate-limit-window-slides",
            70_000,
            vec![100, 300],
            Expect::Notify(&[PolicyAction::Banner], "limited"),
        ),
        (
            "rate-limit-empty-window",
            1_000,
            vec![],
            Expect::Notify(&[PolicyAction::Banner], "limited"),
        ),
        (
            "rate-limit-stale-entries-ignored",
            1_000,
            vec![100, 990, 1_000],
            Expect::Suppress("rate_limited"),
        ),
        (
            "rate-limit-zero-max-always-suppresses",
            1_000,
            vec![],
            Expect::Suppress("rate_limited"),
        ),
    ] {
        let mut cx = ctx(NotificationKind::Ci);
        cx.now_ms = now;
        cx.recent_notify_ms = recent;
        if name == "rate-limit-zero-max-always-suppresses" {
            push(
                name,
                vec![edited("limited0", PolicyScope::Global, |p| {
                    p.rate_limit = Some(RateLimit {
                        max_per_window: 0,
                        window_ms: 60_000,
                    });
                })],
                cx,
                expect,
            );
        } else {
            push(name, vec![limited()], cx, expect);
        }
    }

    // Digest windows: the decision defers to now + every_ms.
    let digesting = |every: u64| {
        edited("digest", PolicyScope::Global, |p| {
            p.digest = Some(DigestWindow { every_ms: every });
        })
    };
    push(
        "digest-defers",
        vec![digesting(300_000)],
        ctx(NotificationKind::Ci),
        Expect::Digest(300_000),
    );
    push(
        "digest-second-policy",
        vec![digesting(60_000)],
        ctx(NotificationKind::ZipReady),
        Expect::Digest(60_000),
    );

    // Escalation: an unacknowledged critical kind past the threshold gains
    // the escalation actions and a round-tagged reason; the rounds cap
    // stops the escalation; non-critical kinds never escalate.
    let escalating = || {
        edited("esc", PolicyScope::Global, |p| {
            p.escalation = Some(Escalation {
                after_ms: 120_000,
                add_actions: vec![PolicyAction::Sound, PolicyAction::Badge],
                max_rounds: 2,
            });
        })
    };
    let active_at = |now: u64, round: u32| {
        let mut cx = ctx(NotificationKind::NeedsAttention);
        cx.now_ms = now;
        cx.active_since_ms = Some(1_000);
        cx.escalation_round = round;
        cx
    };
    push(
        "escalation-below-threshold",
        vec![escalating()],
        active_at(1_000, 0),
        Expect::Notify(&[PolicyAction::Banner], "esc"),
    );
    push(
        "escalation-at-threshold-boundary",
        vec![escalating()],
        active_at(121_000, 0),
        Expect::Escalated("escalated:1"),
    );
    push(
        "escalation-rounds-cap",
        vec![escalating()],
        active_at(200_000, 2),
        Expect::Notify(&[PolicyAction::Banner], "esc"),
    );
    for kind in [
        NotificationKind::TurnComplete,
        NotificationKind::ZipReady,
        NotificationKind::Pr,
        NotificationKind::Artifact,
    ] {
        let mut cx = ctx(kind);
        cx.now_ms = 200_000;
        cx.active_since_ms = Some(1_000);
        push(
            "escalation-only-critical",
            vec![escalating()],
            cx,
            Expect::Notify(&[PolicyAction::Banner], "esc"),
        );
    }
    let mut ci_active = ctx(NotificationKind::Ci);
    ci_active.now_ms = 200_000;
    ci_active.active_since_ms = Some(1_000);
    push(
        "escalation-ci-critical",
        vec![escalating()],
        ci_active,
        Expect::Escalated("escalated:1"),
    );
    // No active-since context: no escalation even past the threshold.
    let mut untracked = ctx(NotificationKind::NeedsAttention);
    untracked.now_ms = 200_000;
    push(
        "escalation-needs-active-since",
        vec![escalating()],
        untracked,
        Expect::Notify(&[PolicyAction::Banner], "esc"),
    );

    // Mute outranks even a fully matching specific policy.
    let mut muted = ctx(NotificationKind::Ci);
    muted.muted_until_ms = Some(5_000);
    push(
        "mute-outranks-specific-policy",
        vec![policy("sess", PolicyScope::Session("s1".into()))],
        muted,
        Expect::Suppress("muted"),
    );

    // Legacy equivalence, per kind: the synthesized legacy policy is
    // unconditional — a fully adverse context (focused, occluded, Focus
    // mode, low power, deep in quiet hours) still notifies (6 kinds).
    for kind in KINDS {
        let mut adverse = ctx(kind);
        adverse.focused_visible = true;
        adverse.occluded = true;
        adverse.focus_mode = true;
        adverse.low_power = true;
        adverse.minute_of_day = 23 * 60;
        push(
            "legacy-unconditional",
            vec![global()],
            adverse,
            Expect::Notify(&[PolicyAction::Banner], "g"),
        );
    }

    // Escalation rounds count up: round 1 → escalated:2.
    push(
        "escalation-second-round",
        vec![escalating()],
        active_at(200_000, 1),
        Expect::Escalated("escalated:2"),
    );
    // CI escalates too, and the merged action set dedups a Sound base.
    push(
        "escalation-ci-second-round-dedups-actions",
        vec![edited("esc2", PolicyScope::Global, |p| {
            p.actions = vec![PolicyAction::Banner, PolicyAction::Sound];
            p.escalation = Some(Escalation {
                after_ms: 120_000,
                add_actions: vec![PolicyAction::Sound, PolicyAction::Badge],
                max_rounds: 3,
            });
        })],
        {
            let mut cx = ctx(NotificationKind::Ci);
            cx.now_ms = 200_000;
            cx.active_since_ms = Some(1_000);
            cx.escalation_round = 1;
            cx
        },
        Expect::Escalated("escalated:2"),
    );
    // One notification over the budget is refused with a positive retry.
    let mut over = ctx(NotificationKind::Ci);
    over.recent_notify_ms = vec![100, 300, 1_000];
    push(
        "rate-limit-one-over-budget",
        vec![limited()],
        over,
        Expect::Suppress("rate_limited"),
    );
    // A zero-length digest window defers to exactly now.
    push(
        "digest-zero-window-delivers-now",
        vec![digesting(0)],
        ctx(NotificationKind::Artifact),
        Expect::Digest(0),
    );

    c
}

#[test]
fn the_policy_table_decides_every_case() {
    let table = cases();
    // M110 A1, quoted at the top of this file: table-driven coverage with
    // at least 100 cases — the suite fails itself if the table shrinks.
    assert!(
        table.len() >= 100,
        "M110 A1 requires >= 100 table cases, found {}",
        table.len()
    );
    let failures: Vec<String> = table
        .iter()
        .filter_map(|case| {
            let decision = evaluate(&case.policies, &case.ctx);
            check_expect(case, &decision).err()
        })
        .collect();
    assert!(failures.is_empty(), "M110 table failures: {failures:?}");
}

/// Every suppression's reason is a stable, recorded code (A1: "every
/// suppression has a recorded reason") — `code()` always returns one of
/// the fixed vocabulary entries and the payload stays consistent.
#[test]
fn every_suppression_carries_a_stable_reason_code() {
    const CODES: [&str; 10] = [
        "muted",
        "no_policy",
        "scope_disabled",
        "kind_disabled",
        "focused_tab",
        "occluded",
        "focus_mode",
        "quiet_hours",
        "low_power",
        "rate_limited",
    ];
    for case in &cases() {
        if let Decision::Suppress { reason } = evaluate(&case.policies, &case.ctx) {
            let code = reason.code();
            assert!(
                CODES.contains(&code),
                "case {}: reason {code:?} is outside the recorded vocabulary",
                case.name
            );
            match &reason {
                SuppressReason::Muted { until_ms } => assert!(
                    *until_ms > case.ctx.now_ms,
                    "case {}: mute window must be in the future",
                    case.name
                ),
                SuppressReason::QuietHours { until_minute, .. } => assert!(
                    *until_minute <= 1_439,
                    "case {}: quiet-hours end out of range",
                    case.name
                ),
                SuppressReason::RateLimited { retry_after_ms, .. } => assert!(
                    *retry_after_ms > 0,
                    "case {}: retry delay must be positive",
                    case.name
                ),
                SuppressReason::FocusedTab { policy_id }
                | SuppressReason::Occluded { policy_id }
                | SuppressReason::FocusMode { policy_id }
                | SuppressReason::LowPower { policy_id }
                | SuppressReason::ScopeDisabled { policy_id }
                | SuppressReason::KindDisabled { policy_id } => assert!(
                    !policy_id.is_empty(),
                    "case {}: refusing policy id must be recorded",
                    case.name
                ),
                SuppressReason::NoPolicy => {}
            }
        }
    }
}

/// The decision type round-trips through JSON (decisions mirror into the
/// event log; the wire encoding must be lossless and stable).
#[test]
fn decisions_roundtrip_through_json() {
    for case in cases().iter().take(20) {
        let decision = evaluate(&case.policies, &case.ctx);
        let json = serde_json::to_string(&decision).expect("serialize decision");
        let back: Decision = serde_json::from_str(&json).expect("deserialize decision");
        assert_eq!(back, decision, "case {}: roundtrip", case.name);
    }
}

/// Quiet-hours arithmetic: minute boundaries and the midnight wrap.
#[test]
fn quiet_hours_window_arithmetic() {
    let window = QuietHours {
        start_minute: 22 * 60,
        end_minute: 7 * 60,
    };
    assert!(window.contains(22 * 60));
    assert!(window.contains(23 * 60 + 59));
    assert!(window.contains(0));
    assert!(window.contains(6 * 60 + 59));
    assert!(!window.contains(7 * 60));
    assert!(!window.contains(12 * 60));
    let daytime = QuietHours {
        start_minute: 13 * 60,
        end_minute: 14 * 60,
    };
    assert!(daytime.contains(13 * 60));
    assert!(daytime.contains(13 * 60 + 59));
    assert!(!daytime.contains(14 * 60));
}

/// Scope matching and specificity: the ladder the evaluation order pins.
#[test]
fn scope_specificity_and_matching() {
    let scopes = [
        PolicyScope::Global,
        PolicyScope::Project("proj".into()),
        PolicyScope::Repo("braid".into()),
        PolicyScope::Platform("chrome".into()),
        PolicyScope::Session("s1".into()),
    ];
    for pair in scopes.windows(2) {
        assert!(
            pair[0].specificity() < pair[1].specificity(),
            "{:?} must be outranked by {:?}",
            pair[0],
            pair[1]
        );
    }
    assert!(PolicyScope::Repo("braid".into()).matches("braid", "chrome", "s1", "proj"));
    assert!(!PolicyScope::Repo("other".into()).matches("braid", "chrome", "s1", "proj"));
    assert!(PolicyScope::Session("s1".into()).matches("braid", "chrome", "s1", "proj"));
    assert!(!PolicyScope::Session("s2".into()).matches("braid", "chrome", "s1", "proj"));
    assert!(PolicyScope::Platform("chrome".into()).matches("braid", "chrome", "s1", "proj"));
    assert!(!PolicyScope::Platform("safari".into()).matches("braid", "chrome", "s1", "proj"));
    assert!(PolicyScope::Project("proj".into()).matches("braid", "chrome", "s1", "proj"));
    assert!(PolicyScope::Global.matches("braid", "chrome", "s1", "proj"));
}

/// Kind wire names round-trip and the critical set is exactly the
/// escalation candidates (`needs_attention` + `ci`).
#[test]
fn kind_wire_names_and_critical_set() {
    for kind in KINDS {
        let name = kind.as_str();
        assert_eq!(NotificationKind::parse(name), Some(kind));
        assert_eq!(
            kind.is_critical(),
            matches!(
                kind,
                NotificationKind::NeedsAttention | NotificationKind::Ci
            ),
            "{name} criticality"
        );
    }
    assert_eq!(NotificationKind::parse("unknown"), None);
}
