//! Tab synchronization: working-window confirmation, alert deduplication and
//! notification suppression policy.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-3/WP-6): the alert decision is a
//! pure function over the session snapshot (H-071), alerts are keyed per
//! `(tab, turn, kind)` so a title change never re-notifies inside one turn
//! (H-047, INV-14), and the per-tab maps stay bounded (H-021).
//!
//! M13 (`docs/milestones/M13.md`): per-tab bookkeeping lives in the bounded
//! [`crate::session`] caches keyed by the stable [`TabKey`]; the dedup ids
//! and bindings mirror into the durable store (T2) and a detected browser
//! restart bumps the session epoch so reused tab ids start clean (A3).

use crate::alert_delivery::{AlertSink, deliver_status_alert, deliver_task_alert};
use crate::drop_inbox;
use crate::metrics;
use crate::metrics::ADAPTER_BLIND_TIME_MS;
use crate::session::TabKey;
use crate::state::DaemonState;
use crate::sync_helpers::restart_boundary;
use braid_model::{AdapterHealth, AdapterHealthState, AgentStatus, TabContextPayload};
use braid_store::WriteOp;
use std::collections::HashSet;

/// Outcome of the pure alert decision for one synced tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertDecision {
    /// Stable alert id components: `(tab key, turn epoch, kind)` (H-047).
    pub turn_epoch: u64,
    pub kind: u8,
    pub alert: braid_platform::AlertKind,
    /// Whether the working window has just been confirmed and the tab left
    /// `Working` (drives the Drop Inbox pass).
    pub turn_completed: bool,
}

/// Pure per-tab alert policy (H-071): given the session bookkeeping, decides
/// whether this sync raises an alert and which stable id it carries. No I/O,
/// no clock, no platform calls. Exactly-once delivery (INV-14) is enforced by
/// the caller inserting the returned `(tab, turn, kind)` id before
/// notifying.
///
/// * `confirmed` — the tab was previously confirmed as working ≥
///   `min_working_ms`.
/// * `turn_epoch` — number of confirmed turns already completed for the tab.
#[must_use]
pub fn decide_alerts(
    status: AgentStatus,
    confirmed: bool,
    turn_epoch: u64,
) -> Option<AlertDecision> {
    let turn_completed = status != AgentStatus::Working && confirmed;
    let kind = match (status, confirmed) {
        (AgentStatus::NeedsAttention, _) => Some((1u8, braid_platform::AlertKind::NeedsAttention)),
        (AgentStatus::Completed, true) => Some((2u8, braid_platform::AlertKind::ZipReady)),
        (AgentStatus::Idle, true) => Some((3u8, braid_platform::AlertKind::TurnComplete)),
        _ => None,
    };
    let (kind, alert) = kind?;
    // ZipReady (2) and TurnComplete (3) collapse onto kind 2 — one "turn
    // finished" alert per turn (INV-14).
    let dedup_kind = if kind == 3 { 2 } else { kind };
    let epoch = if turn_completed {
        turn_epoch + 1
    } else {
        turn_epoch
    };
    Some(AlertDecision {
        turn_epoch: epoch,
        kind: dedup_kind,
        alert,
        turn_completed,
    })
}

/// Processes one `sync_tabs` burst and returns the durable mirror ops (M13
/// T2) for the effects executor: notification dedup ids, binding updates,
/// browser-epoch bumps. Pure state mutation + op list; the caller performs
/// the store I/O (INV-01). The burst duration — which includes the per-tab
/// alert/notification decisions — feeds the M17 `notify.decision_ms` metric.
pub fn process_sync_tabs(
    st: &mut DaemonState,
    tabs: Vec<TabContextPayload>,
    profile: &str,
) -> Vec<WriteOp> {
    let decision_started = std::time::Instant::now();
    let ops = process_sync_tabs_inner(st, tabs, true, profile);
    crate::metrics::record_duration_ms(
        crate::metrics::NOTIFY_DECISION_MS,
        &[],
        decision_started.elapsed().as_secs_f64() * 1_000.0,
    );
    ops
}

/// The sync path for one ASP agent report (M54 T2): identical to
/// [`process_sync_tabs`] except that the M13 A3 browser-restart heuristic is
/// off — CLI-agent reports are independent sessions keyed by their own
/// session id, so a fresh session id of one agent must never evict that
/// agent's live sessions (M55 A3). Session lifecycle is the ASP TTL's job
/// instead.
pub(crate) fn process_report_tabs(
    st: &mut DaemonState,
    tabs: Vec<TabContextPayload>,
) -> Vec<WriteOp> {
    let decision_started = std::time::Instant::now();
    let ops = process_sync_tabs_inner(st, tabs, false, braid_proto::DEFAULT_PROFILE_ID);
    crate::metrics::record_duration_ms(
        crate::metrics::NOTIFY_DECISION_MS,
        &[],
        decision_started.elapsed().as_secs_f64() * 1_000.0,
    );
    ops
}

/// The pre-M17 body of [`process_sync_tabs`], split so the metric wraps the
/// whole decision pipeline without duplicating it.
fn process_sync_tabs_inner(
    st: &mut DaemonState,
    tabs: Vec<TabContextPayload>,
    detect_restarts: bool,
    profile: &str,
) -> Vec<WriteOp> {
    let now = st.platform.clock.now_millis();
    let mut ops: Vec<WriteOp> = Vec::new();
    let mut cached_repos: Option<Vec<(String, std::path::PathBuf)>> = None;

    // M13 A3 + M46 A3: detect restart boundaries per `(browser, profile)`
    // identity before touching state.
    if detect_restarts {
        let mut bursts: std::collections::HashMap<(String, String), HashSet<(i64, i64)>> =
            std::collections::HashMap::new();
        for t in &tabs {
            bursts
                .entry((t.browser.clone(), profile.to_string()))
                .or_default()
                .insert((t.window_id, t.tab_id));
        }
        for ((browser, burst_profile), burst) in &bursts {
            if restart_boundary(st, browser, burst_profile, burst, now) {
                ops.extend(st.bump_browser_epoch_in(browser, burst_profile));
                ops.push(st.browser_epochs_op());
            }
        }
    }
    // M193 (`docs/milestones/M193.md`): scan the burst's adapter text
    // for limit banners (T1) and deliver the once-per-reset
    // notifications (T2/A2) with the T3 persistence ops. The scan reads
    // the payloads, so it runs before the per-tab move loop.
    ops.extend(crate::rate_limit::observe_and_notify(st, &tabs, now));
    for t in tabs {
        ops.extend(sync_one_tab(st, t, profile, now, &mut cached_repos));
    }
    // M116 (`docs/milestones/M116.md`): the maintenance pass's attention
    // ops (due snoozed returns, resolved retention drops, session-end
    // auto-resolves) fold into the burst's store batch.
    ops.extend(st.prune_stale());
    // M110 T3: the digest flush rides the burst cadence — due buckets
    // deliver their localized coalesced copy (no new timers, INV-01).
    crate::notify_policy::flush_digests(st, now);
    // M8: the tab snapshot is the dashboard's primary input; wake subscribers
    // once per sync burst (they coalesce on the watch channel).
    st.mark_dashboard_changed();
    ops
}

/// M37 T4 (`docs/milestones/M37.md`): blind-time per adapter accumulates
/// while consecutive reports for the same adapter stay `Blind` — the
/// inter-report delta is charged to `adapter.blind_time_ms`. A healthy
/// report or an adapter switch closes the streak (INV-15: honest state).
/// Split out of [`sync_one_tab`] to keep it under the M1 A3 line budget.
fn track_blind_streak(
    session: &mut crate::session::TabSession,
    health: Option<&AdapterHealth>,
    now: u64,
) {
    match (health, session.blind_streak.as_mut()) {
        (Some(health), Some((adapter, since_ms)))
            if health.state == AdapterHealthState::Blind && health.adapter_id == *adapter =>
        {
            metrics::increment(
                ADAPTER_BLIND_TIME_MS,
                &[("adapter", adapter.as_str())],
                now.saturating_sub(*since_ms),
            );
            *since_ms = now;
        }
        (Some(health), _) if health.state == AdapterHealthState::Blind => {
            session.blind_streak = Some((health.adapter_id.clone(), now));
        }
        _ => {
            session.blind_streak = None;
        }
    }
}

/// M38 T2 (`docs/milestones/M38.md`): every claim is revalidated through
/// the per-tab machine — the shared spec the extension twin also runs,
/// pinned by the shared vectors. The daemon decides on the machine's view,
/// not the raw claim. One bypass: a turn the second guard already confirmed
/// (≥ the per-platform working window) that now reports a lower status is a
/// genuine turn end (the `anti_glitch.rs` contract, INV-14 alert path),
/// never flap to be damped. Returns the effective (validated) status, the
/// working-streak start before this burst and whether this burst cleared a
/// live attention state by resuming work (the M115 resume trigger: the
/// machine moved `NeedsAttention` → `Working`, so the previous turn's delivered
/// banners are stale).
fn revalidate_claim(
    session: &mut crate::session::TabSession,
    t: &TabContextPayload,
    now: u64,
    window_ms: u64,
) -> (AgentStatus, Option<u64>, bool) {
    let outcome = session
        .machine
        .observe(&braid_model::status_machine::StatusObservation {
            at_ms: now,
            source: braid_model::status_machine::Source::Reported,
            status: crate::session::observed_from_v1(t.status),
            kind: None,
            turn_id: None,
            hidden: None,
        });
    let machine_view = session.machine.status().to_v1();
    let previous_confirmed = session.confirmed_working;
    let claimed = t.status;
    let effective = if previous_confirmed
        && claimed != AgentStatus::Working
        && machine_view == AgentStatus::Working
    {
        claimed
    } else {
        machine_view
    };
    let streak_start_before = session.working_since_ms;
    if effective == AgentStatus::Working {
        if session.working_since_ms.is_none() {
            session.working_since_ms = Some(now);
        }
        let started_at = session.working_since_ms.unwrap_or(now);
        if now.saturating_sub(started_at) >= window_ms {
            session.confirmed_working = true;
        }
    } else {
        session.working_since_ms = None;
    }
    let resumed_from_attention = matches!(
        outcome.previous,
        braid_model::status_machine::StatusV2::NeedsAttention(_)
    ) && outcome.current
        == braid_model::status_machine::StatusV2::Working;
    (effective, streak_start_before, resumed_from_attention)
}

/// M13 A3 + T2 per-tab half of [`process_sync_tabs`]: session bookkeeping,
/// the alert decision, durable mirror ops and the notification. Split out to
/// keep both functions under the M1 A3 line budget.
fn sync_one_tab(
    st: &mut DaemonState,
    mut t: TabContextPayload,
    profile: &str,
    now: u64,
    cached_repos: &mut Option<Vec<(String, std::path::PathBuf)>>,
) -> Vec<WriteOp> {
    let mut ops: Vec<WriteOp> = Vec::new();
    let key = TabKey::with_profile(
        &t.browser,
        profile,
        t.window_id,
        t.tab_id,
        st.browser_epoch_in(&t.browser, profile),
    );
    let is_first_seen = st.sessions.peek(&key).is_none();
    // M72 T1/T2 (`docs/milestones/M72.md`): the durable session identity —
    // one record per conversation, keyed by the identity grammar (A1: no
    // tab id in the key). The kind derives from the reporter (editor
    // companions vs web adapters); the repo binding rides the session.
    let kind = if braid_platform::editor::is_editor_browser(&t.browser) {
        braid_model::session_identity::SessionKind::Editor
    } else {
        braid_model::session_identity::SessionKind::Web
    };
    let conversation = t.conversation_id.clone().unwrap_or_else(|| t.url.clone());
    let bound_repo = st.bindings.lookup(&key).map(str::to_string);
    if let Some(record) = st.session_registry.observe(
        &crate::agent_sessions::SessionSeed {
            kind: &kind,
            agent_id: &t.browser,
            profile,
            conversation: &conversation,
            repo: bound_repo.as_deref(),
            title: Some(&t.title),
        },
        now,
    ) {
        match crate::agent_sessions::session_upsert_op(record) {
            Ok(op) => ops.push(op),
            Err(err) => tracing::warn!("session mirror op failed: {err}"),
        }
    }
    let session_id = st
        .session_registry
        .summary(&braid_model::session_identity::compose_session_id(
            &kind,
            &t.browser,
            profile,
            &conversation,
        ))
        .map(|summary| summary.id);
    st.sessions.touch(&key, now);
    let Some(session) = st.sessions.edit(&key) else {
        return ops;
    };
    let (effective, streak_start_before, resumed_from_attention) = revalidate_claim(
        session,
        &t,
        now,
        st.config.notifications.min_working_ms_for(&t.browser),
    );
    if effective == AgentStatus::Working && streak_start_before.is_none() {
        // M40 T3: the streak opened — the turn starts on the analytics
        // channel (id correlates with the alert dedup id, H-071).
        let turn_id = key.turn_id(session.turn_epoch + 1);
        // M95 T1 (`docs/milestones/M95.md`): the in-flight turn stamps the
        // durable session too — the open entry the `session.timeline`
        // serves, metadata only (T4). The stamp persists through the same
        // mirror ops the observation pushed.
        if let Some(record) = session_id
            .as_deref()
            .and_then(|id| st.session_registry.summary_mut(id))
        {
            record.begin_open_turn(turn_id.clone(), now);
            match crate::agent_sessions::session_upsert_op(record) {
                Ok(op) => ops.push(op),
                Err(err) => tracing::warn!("session open-turn op failed: {err}"),
            }
        }
        st.turn_events.publish(braid_model::TurnEvent::TurnStarted {
            turn_id,
            at_ms: now,
        });
    }
    track_blind_streak(session, t.adapter_health.as_ref(), now);
    // M43 T1/T3: the task claim revalidates through the per-tab task
    // machine (shared spec + vectors with the extension twin). A phase ENTRY
    // of `waiting_review`/`failed` raises the task alert with the PR deep
    // link (A1); repeats and sticky terminals never re-alert (INV-14).
    let task_alert: Option<(u8, braid_platform::AlertKind, String)> =
        t.task.as_ref().and_then(|task| {
            let outcome =
                session
                    .task_machine
                    .observe(&braid_model::task_machine::TaskObservation {
                        at_ms: now,
                        task_id: task.task_id.clone(),
                        phase: crate::session::task_phase_from_wire(task.phase),
                        pr_url: task.pr_url.clone(),
                        repo_ref: task.repo_ref.clone(),
                    });
            if !outcome.changed {
                return None;
            }
            let pr_link = || task.pr_url.clone().unwrap_or_else(|| t.url.clone());
            match outcome.current {
                Some(braid_model::task_machine::TaskPhase::WaitingReview) => {
                    Some((4u8, braid_platform::AlertKind::TaskReview, pr_link()))
                }
                Some(braid_model::task_machine::TaskPhase::Failed) => {
                    Some((5u8, braid_platform::AlertKind::TaskFailed, pr_link()))
                }
                _ => None,
            }
        });
    let was_confirmed_working = session.confirmed_working;
    let current_epoch = session.turn_epoch;
    let decision = decide_alerts(effective, was_confirmed_working, current_epoch);
    if resumed_from_attention {
        // M115 T1 (`docs/milestones/M115.md`): the resume trigger — the
        // machine cleared a live attention state because the agent went
        // back to working, so the previous turn's delivered banners for
        // this tab are stale and withdraw (`resume` reason) before this
        // burst may deliver its own.
        crate::notification_lifecycle::withdraw_resumed_turn(
            st,
            &key.browser,
            key.window_id,
            key.tab_id,
        );
        // M116 T1 (`docs/milestones/M116.md`): the same event auto-resolves
        // the tab's live attention items — the agent moved on, the queue
        // entry is stale (T1: "auto-resolve on user focus/completion").
        ops.extend(crate::attention_inbox::resolve_for_tab(
            st,
            &key.browser,
            key.window_id,
            key.tab_id,
            now,
        ));
    }
    if let Some(decision) = &decision {
        if decision.turn_completed {
            let session = st.sessions.edit(&key);
            if let Some(session) = session {
                session.confirmed_working = false;
                session.turn_epoch = decision.turn_epoch;
            }
            drop_inbox::spawn_sync_drop_inbox(
                st.platform.notifier.clone(),
                crate::notify_policy::NotifyGate::from_state(st),
            );
            // M40 T3 (`docs/milestones/M40.md`): a confirmed completion
            // closes the turn on the analytics channel, carrying its
            // duration (now − streak start).
            if let Some(started_at) = streak_start_before {
                st.turn_events
                    .publish(braid_model::TurnEvent::TurnCompleted {
                        turn_id: key.turn_id(decision.turn_epoch),
                        at_ms: now,
                        duration_ms: now.saturating_sub(started_at),
                    });
            }
            // M72 T1: the turn stamp rides the durable session too (the
            // bounded metadata list, INV-13); `kind`/`conversation` are
            // the sync-one-tab locals computed above.
            let id = braid_model::session_identity::compose_session_id(
                &kind,
                &t.browser,
                profile,
                &conversation,
            );
            if let Some(record) = st.session_registry.summary_mut(&id) {
                // M95 T1: the completion folds the open turn into the
                // bounded ring with its measured duration (`None` when the
                // streak start predates the observation — replay honesty,
                // INV-15); `push_turn`'s stamp-only shape is gone.
                let duration = streak_start_before.map(|started_at| now.saturating_sub(started_at));
                record.complete_open_turn(key.turn_id(decision.turn_epoch), duration, now);
                match crate::agent_sessions::session_upsert_op(record) {
                    Ok(op) => ops.push(op),
                    Err(err) => tracing::warn!("session turn op failed: {err}"),
                }
            }
        }
        // Exactly-once (INV-14): the stable (tab, turn, kind) id is
        // inserted before notifying, so a title change inside the same
        // turn cannot re-notify (H-047/H-071). M13 T2/A2: the id is
        // mirrored into the store so a restart suppresses re-notify.
        deliver_status_alert(
            st,
            AlertSink {
                key: &key,
                tab: &t,
                now,
                is_first_seen,
                cached_repos,
                session_id: session_id.clone(),
            },
            *decision,
            &mut ops,
        );
    }
    // M43 T3: task alerts ride the same dedup/suppression discipline.
    deliver_task_alert(
        st,
        AlertSink {
            key: &key,
            tab: &t,
            now,
            is_first_seen,
            cached_repos,
            session_id: session_id.clone(),
        },
        task_alert,
        &mut ops,
    );
    // The stored payload carries the revalidated status (M38 T2): the
    // dashboard, the snapshot store and the subscription deltas all see the
    // machine's view, never a raw flap.
    t.status = effective;
    st.tabs.insert(key, (t, now));
    ops
}

/// Handles an explicit `tab.closed` signal (M13 T1 eviction): drops the tab's
/// session, payload, binding and returns the durable ops. The extension
/// gains a sender later (M39 conversation identity); the daemon honors the
/// event as soon as any peer announces it.
pub fn process_tab_closed(
    st: &mut DaemonState,
    browser: &str,
    profile: &str,
    window_id: i64,
    tab_id: i64,
) -> Vec<WriteOp> {
    let key = TabKey::with_profile(
        browser,
        profile,
        window_id,
        tab_id,
        st.browser_epoch_in(browser, profile),
    );
    st.sessions.evict(&key);
    st.tabs.remove(&key);
    st.bindings.evict(&key);
    st.mark_dashboard_changed();
    vec![DaemonState::forget_binding_op(&key)]
}

#[cfg(test)]
mod tests {
    use super::decide_alerts;
    use braid_model::AgentStatus;
    use braid_platform::AlertKind;

    /// H-071/H-047 (INV-14): the alert id is scoped to `(tab, turn, kind)` —
    /// the caller suppresses repeats of the same id, so a title change inside
    /// one turn can never re-notify. The policy must hand out the *same* id
    /// for repeats of the same turn.
    #[test]
    fn turn_scoped_ids_never_renotify_on_title_change() {
        let first = decide_alerts(AgentStatus::Idle, true, 0);
        assert!(first.is_some(), "first confirmed turn must yield an alert");
        assert_eq!(first.map(|d| d.kind), Some(2));
        assert_eq!(first.map(|d| d.turn_epoch), Some(1));
        let repeat = decide_alerts(AgentStatus::Idle, false, 1);
        assert!(
            repeat.is_none(),
            "an unconfirmed repeat of the same turn must not yield a new alert id"
        );
        let next = decide_alerts(AgentStatus::Idle, true, 1);
        assert!(next.is_some(), "next confirmed turn must yield an alert");
        assert_eq!(next.map(|d| d.turn_epoch), Some(2));
        assert_eq!(next.map(|d| d.kind), Some(2));
    }

    /// `ZipReady` and `TurnComplete` collapse onto one alert id per turn (INV-14).
    #[test]
    fn completed_then_idle_alerts_once_per_turn() {
        let zip = decide_alerts(AgentStatus::Completed, true, 0);
        assert!(zip.is_some(), "zip alert must be produced");
        assert_eq!(zip.map(|d| d.kind), Some(2));
        assert_eq!(zip.map(|d| d.turn_epoch), Some(1));
        assert!(decide_alerts(AgentStatus::Idle, false, 1).is_none());
    }

    /// `NeedsAttention` carries a stable per-turn id without confirmation.
    #[test]
    fn needs_attention_is_stable_per_turn() {
        let first = decide_alerts(AgentStatus::NeedsAttention, false, 4);
        assert!(first.is_some(), "attention alert must be produced");
        assert_eq!(first.map(|d| d.kind), Some(1));
        assert_eq!(first.map(|d| d.turn_epoch), Some(4));
        let repeat = decide_alerts(AgentStatus::NeedsAttention, false, 4);
        assert_eq!(
            repeat.map(|d| d.turn_epoch),
            Some(4),
            "same turn ⇒ same id ⇒ caller suppresses"
        );
        assert_eq!(repeat.map(|d| d.kind), Some(1));
    }

    /// Unconfirmed Idle/Completed turns never alert.
    #[test]
    fn unconfirmed_transitions_stay_quiet() {
        assert!(decide_alerts(AgentStatus::Idle, false, 0).is_none());
        assert!(decide_alerts(AgentStatus::Completed, false, 0).is_none());
        assert!(decide_alerts(AgentStatus::Working, true, 0).is_none());
        assert!(decide_alerts(AgentStatus::Working, false, 0).is_none());
    }

    /// Kind payload sanity for the notification copy path.
    #[test]
    fn alert_kinds_map_to_platform_alerts() {
        let attention = decide_alerts(AgentStatus::NeedsAttention, false, 0).map(|d| d.alert);
        assert_eq!(attention, Some(AlertKind::NeedsAttention));
        let zip = decide_alerts(AgentStatus::Completed, true, 0).map(|d| d.alert);
        assert_eq!(zip, Some(AlertKind::ZipReady));
        let done = decide_alerts(AgentStatus::Idle, true, 0).map(|d| d.alert);
        assert_eq!(done, Some(AlertKind::TurnComplete));
    }
}
