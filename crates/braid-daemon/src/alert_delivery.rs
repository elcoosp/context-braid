//! The shared notification-delivery tail (M13 T2; M43 T3), gated by the
//! M110 policy engine (`docs/milestones/M110.md`): the repo label comes
//! from the matcher (the M43 task hints decide first, A2), the pure
//! [`crate::notify_policy`] gate decides notify/digest/suppress with a
//! recorded reason, then the winning action set delivers through the
//! platform. Extracted from `sync` to keep both functions under the M1 A3
//! line budget; the sink structs bundle per-tab identity so the helpers
//! stay under the pedantic arity limit and the burst reads the clock
//! exactly once.

use crate::session::TabKey;
use crate::state::DaemonState;
use braid_model::TabContextPayload;
use braid_model::notify_policy::{Decision, NotificationKind, PolicyAction};
use braid_platform::NotificationPayload;
use braid_store::WriteOp;

/// Outcome of the pure alert decision for one synced tab (re-exported from
/// [`crate::sync`] so both delivery halves share the decision type).
use crate::sync::AlertDecision;

/// The shared per-alert sink (M13 T2; M43 T3): per-tab identity + the
/// burst-scoped repo cache, keeping the helpers under the pedantic arity
/// limit with one clock read per burst.
pub(crate) struct AlertSink<'a> {
    pub(crate) key: &'a TabKey,
    pub(crate) tab: &'a TabContextPayload,
    pub(crate) now: u64,
    pub(crate) is_first_seen: bool,
    pub(crate) cached_repos: &'a mut Option<Vec<(String, std::path::PathBuf)>>,
    /// M72 T3 (`docs/milestones/M72.md`): the stable session id, when the
    /// reporter published one — the dedup ids key on the session, so tab-id
    /// reuse across conversations cannot cross sessions (A2).
    pub(crate) session_id: Option<String>,
}

/// One decided alert handed to [`deliver_decided`], bundled so the helper
/// stays under the pedantic arity limit (the M13 sink convention).
struct DecidedAlert<'a> {
    tab: &'a TabContextPayload,
    alert: braid_platform::AlertKind,
    notify_url: &'a str,
    alert_code: u8,
    repo_label: &'a str,
    kind: NotificationKind,
    dedup_id: &'a str,
    now: u64,
    session_id: Option<&'a str>,
    focused_visible: bool,
    occluded: bool,
    /// M114 A2: the winning policy's sound override (`None` for the
    /// escalation re-notifies — their `policy_id` is the
    /// `escalated:<round>` token, so the per-kind section decides).
    sound_override: Option<braid_model::config_notify::SoundChoice>,
}

/// Resolves the repo label for one alert: the matcher over the burst's
/// cached discovery result first (M43 task hints decide first, A2), the
/// learned binding fallback, the workspace default last. The per-burst
/// memo keeps one lookup per burst; the state's bounded TTL cache keeps
/// one discovery pass across bursts instead of rescanning the host's repo
/// roots on every alert.
fn resolve_repo_label(
    st: &mut DaemonState,
    key: &TabKey,
    tab: &TabContextPayload,
    cached_repos: &mut Option<Vec<(String, std::path::PathBuf)>>,
    now_ms: u64,
) -> String {
    let repos = cached_repos.get_or_insert_with(|| {
        // M66: the sync-path prefilter uses the same discovery engine
        // and roots as the dashboard assembly.
        st.discovery_cache
            .lookup(
                &st.discovery,
                &crate::catalogue::config_roots(&st.config),
                &st.config.resolved_pinned(),
                &[],
                now_ms,
            )
            .unwrap_or_default()
    });
    braid_model::match_tab_to_repo(tab, repos, &st.bindings.flat_map())
        .or_else(|| st.bindings.lookup(key).map(str::to_string))
        .unwrap_or_else(|| "Workspace".into())
}

/// M112 T2 (`docs/milestones/M112.md`): resolves the repo's optional
/// sparkline attachment from the M11 snapshot store — the path the last
/// dashboard assembly already rendered through the M109 graphics service
/// (content-addressed, so zero new I/O here; INV-01: the delivery tail
/// never renders). `None` when the gate is off, no snapshot is wired, or
/// the repo has no chart yet — the notification posts without an image
/// (honest degrade, INV-15).
fn notification_attachment(
    st: &DaemonState,
    repo_label: &str,
) -> Option<braid_platform::NotificationAttachment> {
    if !st.config.notifications.attachment.enabled {
        return None;
    }
    let store = st.snapshot_charts.as_ref()?;
    let snapshot = store.load();
    snapshot
        .projects
        .iter()
        .find(|project| project.repo_name == repo_label && !project.sparkline_png_path.is_empty())
        .map(|project| braid_platform::NotificationAttachment {
            path: project.sparkline_png_path.clone(),
            kind: braid_platform::AttachmentKind::Sparkline,
        })
}

/// Builds the platform payload for one alert. M112 T1 (`docs/milestones/
/// M112.md`): the payload carries the stable session id (thread identity,
/// A2), the config-gated adapter-provided turn summary (metadata only),
/// the relevance score, the interruption level by kind (T3) and the
/// optional chart attachment (T2); then the localized copy is stamped once
/// (`rendered`) so the app channel and the one-shot argv transport serve
/// byte-identical copy.
///
/// M114 T1/T2 (`docs/milestones/M114.md`): the sound decision is stamped
/// the same way — the M114 gate resolves `[notifications.sound]` (with the
/// winning policy's override) and rate-limits rapid repeats, so the app
/// channel and the one-shot helper play exactly one, configured sound (A1).
fn payload_for(st: &mut DaemonState, a: &DecidedAlert<'_>) -> NotificationPayload {
    let age_ms = a.now.saturating_sub(a.tab.updated_at_ms);
    let relevance = braid_model::relevance::relevance_score(
        a.kind,
        a.focused_visible,
        a.occluded,
        age_ms,
        braid_model::session_identity::SESSION_STALE_AFTER_MS,
    );
    // PRIVACY.md: titles by default — the adapter-provided summary (page-
    // derived, reporter-capped at 256 chars) rides only when the user opted
    // in through `[notifications.content] turn_summary`.
    let summary = if st.config.notifications.content.turn_summary
        && !a.tab.context_snippet.trim().is_empty()
    {
        Some(a.tab.context_snippet.chars().take(256).collect::<String>())
    } else {
        None
    };
    let attachment = notification_attachment(st, a.repo_label);
    let artifact_id = notification_artifact_id(st, a.tab);
    // M114 T2/A2: resolve + rate-limit the sound before the payload moves
    // (the file-existence check rides the delivery tail's I/O profile; the
    // gate never runs while the registry actor holds its lock).
    let gated_sound = crate::sound::gate_alert_sound(
        &st.config.notifications.sound,
        &st.sound_recent,
        a.sound_override.as_ref(),
        a.alert,
        a.repo_label,
        a.now,
        &crate::sound::sound_dirs(&st.home),
    );
    let interruption = braid_platform::interruption_for(a.alert);
    let payload = NotificationPayload {
        repo_name: a.repo_label.to_string(),
        browser: a.tab.browser.clone(),
        window_id: a.tab.window_id,
        tab_id: a.tab.tab_id,
        url: a.notify_url.to_string(),
        kind: a.alert,
        raw_title: a.tab.title.clone(),
        session_id: a.session_id.map(str::to_string),
        summary,
        relevance: Some(relevance),
        interruption,
        attachment,
        rendered: None,
        actions: Vec::new(),
        // M114 A1: the effective sound honors the interruption level — a
        // `Passive` kind is system-suppressed and stamps silent.
        sound: braid_platform::effective_sound(&gated_sound, interruption),
        // M115 T1 (`docs/milestones/M115.md`): the dedup id IS the stable
        // `(session, turn, kind)` identity — stamped so every transport
        // renders the same notification-center identifier and a re-notify
        // of the same turn updates the banner in place (A2) instead of
        // stacking one. The escalation rounds intentionally ride their
        // fresh `:esc<n>` ids (the M110 design), so the ledger tracks the
        // exact identifier each banner was delivered under.
        identifier: a.dedup_id.to_string(),
        summary_argument: None,
    };
    // M113 T1/A2: the per-kind action set with its rendered labels —
    // resolved once here, exactly like the M112 copy, so the app channel
    // and the one-shot helper serve identical buttons.
    braid_platform::stamp_rendered_copy(braid_platform::stamp_notification_actions(
        payload,
        st.config.notifications.mute_duration_ms,
        artifact_id.as_deref(),
    ))
}

/// M113 T1: the artifact id the zip-bearing alerts' apply action carries —
/// the most recent `Captured` zip in the M132 ledger for the alerting
/// conversation (the identity the extension published). `None` when no
/// capture resolved for the conversation: the apply button is omitted
/// instead of offered dead (INV-15 honest state), and the app-side handler
/// surfaces the honest "no longer available" degradation (T3).
fn notification_artifact_id(st: &DaemonState, tab: &TabContextPayload) -> Option<String> {
    let conversation = tab.conversation_id.as_deref()?;
    st.capture_events
        .iter()
        .rev()
        .find(|event| {
            event.status == braid_proto::CaptureStatus::Captured
                && event.kind == braid_proto::CaptureArtifactKind::Zip
                && event.conversation_id == conversation
        })
        .map(|event| event.artifact_id.clone())
}

/// The composed focus/occlusion context for one tab: the platform
/// occlusion probe runs only when the tab is focused (the legacy cost
/// profile — a background tab can never be focused-visible).
fn focus_context(st: &DaemonState, tab: &TabContextPayload) -> (bool, bool) {
    if !tab.is_focused {
        return (false, false);
    }
    let unobstructed = st
        .platform
        .windows
        .is_window_unobstructed_on_screen(&tab.browser, tab.window_bounds);
    (unobstructed, !unobstructed)
}

/// Consumes one decided alert: mirrors the dedup id into the store (A3:
/// a restart suppresses the re-notify), then delivers per the M110
/// decision — immediate actions, a digest offer, or nothing but the
/// recorded reason (suppress).
fn deliver_decided(
    st: &mut DaemonState,
    a: &DecidedAlert<'_>,
    out: Decision,
    policies: &[braid_model::notify_policy::NotificationPolicy],
    ops: &mut Vec<WriteOp>,
) {
    ops.push(WriteOp::RecordNotification {
        dedup_key: a.dedup_id.to_string(),
        kind: i64::from(a.alert_code),
        at_ms: a.now,
    });
    match out {
        Decision::Suppress { .. } => {}
        Decision::Digest { policy_id, .. } => {
            let due = crate::notify_policy::digest_due_ms(policies, &policy_id, a.now);
            let payload = payload_for(st, a);
            crate::notify_policy::offer_digest(st, a.kind, payload, due);
        }
        Decision::Notify {
            actions, policy_id, ..
        } => {
            // M114 A2: the winning policy may override the sound; the
            // escalation re-notifies (`escalated:<round>` ids) fall back
            // to the per-kind section.
            let sound_override = policies
                .iter()
                .find(|policy| policy.id == policy_id)
                .and_then(|policy| policy.sound.clone());
            let a = DecidedAlert {
                sound_override,
                ..*a
            };
            if actions.contains(&PolicyAction::Digest) {
                let due = crate::notify_policy::digest_due_ms(policies, &policy_id, a.now);
                let payload = payload_for(st, &a);
                crate::notify_policy::offer_digest(st, a.kind, payload, due);
            } else {
                let payload = payload_for(st, &a);
                crate::notify_policy::apply_actions(st, a.alert, &payload, &actions);
                // M115 T1: the banner enters the lifecycle ledger — the
                // withdrawal triggers (focus, resume, mute, session end)
                // and the transient expiry (T2) key on the stamped
                // identifier.
                crate::notification_lifecycle::record_delivery(st, &payload, a.now);
                // M116 T1 (`docs/milestones/M116.md`): the delivered alert
                // raises (or refreshes) its attention item — the queue
                // entry the inbox lists, the ack/snooze triage acts on and
                // the jump consumes, keyed by the same stable identifier.
                if let Some(op) =
                    crate::attention_inbox::record_alert(st, &payload, a.dedup_id, a.now)
                {
                    ops.push(op);
                }
                // M114 T2: only an audible play opens the rate window —
                // recorded after the banner actually delivered.
                crate::sound::record_played(&mut st.sound_recent, &payload, a.repo_label, a.now);
                st.notify_recent.record(a.repo_label, a.kind, a.now);
            }
        }
    }
}

/// M13 T2/A2 + H-047/H-071: the status-alert delivery half — the stable
/// `(tab, turn, kind)` dedup id, the mirror op and the M110-gated
/// delivery. A consumed id never re-decides; a delivered critical alert
/// feeds the escalation tracker (T3), whose re-notifies carry fresh
/// `:esc<n>` ids so the dedup gate cannot swallow them.
pub(crate) fn deliver_status_alert(
    st: &mut DaemonState,
    sink: AlertSink<'_>,
    decision: AlertDecision,
    ops: &mut Vec<WriteOp>,
) {
    let AlertSink {
        key,
        tab,
        now,
        is_first_seen,
        cached_repos,
        session_id,
    } = sink;
    let dedup_id = session_id.as_deref().map_or_else(
        || key.alert_dedup_id(decision.turn_epoch, decision.kind),
        |session_id| {
            crate::agent_sessions::session_alert_dedup_id(
                session_id,
                decision.turn_epoch,
                decision.kind,
            )
        },
    );
    let kind = crate::notify_policy::kind_of(decision.alert);
    let first = st.alert_dedup.insert(dedup_id.clone(), now) && !is_first_seen;
    let (focused_visible, occluded) = focus_context(st, tab);
    let session_key = session_id.as_deref().unwrap_or("");
    if first {
        let repo_label = resolve_repo_label(st, key, tab, cached_repos, now);
        let active = st.notify_escalations.context(&dedup_id);
        let out = crate::notify_policy::decide(
            st,
            crate::notify_policy::NotifyRequest {
                kind,
                repo: &repo_label,
                platform_id: &tab.browser,
                session_id: session_key,
                focused_visible,
                occluded,
                active,
            },
            now,
        );
        let policies = st.config.notifications.effective_policies();
        deliver_decided(
            st,
            &DecidedAlert {
                tab,
                alert: decision.alert,
                notify_url: &tab.url,
                alert_code: decision.kind,
                repo_label: &repo_label,
                kind,
                dedup_id: &dedup_id,
                now,
                session_id: session_id.as_deref(),
                focused_visible,
                occluded,
                // The winning policy's override is resolved inside
                // `deliver_decided` (it holds the decision's policy id).
                sound_override: None,
            },
            out,
            &policies,
            ops,
        );
        if kind.is_critical() {
            st.notify_escalations.note(&dedup_id, now);
        }
    } else if kind.is_critical() {
        let repo_label = resolve_repo_label(st, key, tab, cached_repos, now);
        escalate_critical_alert(
            st,
            &EscalationCheck {
                tab,
                session_id: session_key,
                repo_label: &repo_label,
                dedup_id: &dedup_id,
                kind,
                alert_code: decision.kind,
                focused_visible,
                occluded,
                now,
            },
            ops,
        );
    }
}

/// The T3 escalation check for an already-delivered critical alert: the
/// quiet evaluation re-runs the gate each burst; only an escalated notify
/// (past the configured threshold, under the rounds cap) delivers again,
/// under a fresh `:esc<n>` dedup id. The bundle keeps the helper under
/// the pedantic arity limit.
struct EscalationCheck<'a> {
    tab: &'a TabContextPayload,
    session_id: &'a str,
    repo_label: &'a str,
    dedup_id: &'a str,
    kind: NotificationKind,
    alert_code: u8,
    focused_visible: bool,
    occluded: bool,
    now: u64,
}

fn escalate_critical_alert(
    st: &mut DaemonState,
    check: &EscalationCheck<'_>,
    ops: &mut Vec<WriteOp>,
) {
    let EscalationCheck {
        tab,
        session_id,
        repo_label,
        dedup_id,
        kind,
        alert_code,
        focused_visible,
        occluded,
        now,
    } = *check;
    let Some((since, round)) = st.notify_escalations.context(dedup_id) else {
        return;
    };
    let out = crate::notify_policy::decide_quiet(
        st,
        crate::notify_policy::NotifyRequest {
            kind,
            repo: repo_label,
            platform_id: &tab.browser,
            session_id,
            focused_visible,
            occluded,
            active: Some((since, round)),
        },
        now,
    );
    let Decision::Notify {
        actions, reason, ..
    } = out
    else {
        return;
    };
    if !reason.starts_with("escalated:") {
        return;
    }
    let esc_id = format!("{dedup_id}:esc{round}");
    if !st.alert_dedup.insert(esc_id.clone(), now) {
        return;
    }
    ops.push(WriteOp::RecordNotification {
        dedup_key: esc_id,
        kind: i64::from(alert_code),
        at_ms: now,
    });
    let payload = payload_for(
        st,
        &DecidedAlert {
            tab,
            alert: braid_platform::AlertKind::NeedsAttention,
            notify_url: &tab.url,
            alert_code,
            repo_label,
            kind,
            dedup_id,
            now,
            session_id: Some(session_id).filter(|id| !id.is_empty()),
            focused_visible,
            occluded,
            // The escalation round's `policy_id` is the `escalated:<round>`
            // token, not a policy — the per-kind section decides (M114 A2).
            sound_override: None,
        },
    );
    crate::notify_policy::apply_actions(
        st,
        braid_platform::AlertKind::NeedsAttention,
        &payload,
        &actions,
    );
    // M115 T1: the escalation banner enters the lifecycle ledger under its
    // own `:esc<n>` identifier, so a focus/mute/session-end withdrawal
    // clears exactly the banners that were delivered.
    crate::notification_lifecycle::record_delivery(st, &payload, now);
    // M116 T1 (`docs/milestones/M116.md`): the escalation round refreshes
    // the BASE item (keyed by the un-suffixed dedup id — the escalation is
    // the same unhandled need, never a second queue entry).
    if let Some(op) = crate::attention_inbox::record_alert(st, &payload, dedup_id, now) {
        ops.push(op);
    }
    // M114 T2: an audible escalation play opens the rate window like any
    // other delivered sound.
    crate::sound::record_played(&mut st.sound_recent, &payload, repo_label, now);
    st.notify_recent.record(repo_label, kind, now);
    st.notify_escalations.advance(dedup_id);
    crate::metrics::increment(
        crate::notify_policy::DECISIONS_METRIC,
        &[("outcome", "notify"), ("reason", reason.as_str())],
        1,
    );
}

/// M43 T3: the task-alert delivery half — dedup keyed by the task id
/// (INV-14), the PR-deep-link notification (A1) and the same M110 gate
/// (task alerts decide as `pr` kinds; they never escalate).
pub(crate) fn deliver_task_alert(
    st: &mut DaemonState,
    sink: AlertSink<'_>,
    task_alert: Option<(u8, braid_platform::AlertKind, String)>,
    ops: &mut Vec<WriteOp>,
) {
    let Some((kind, alert, notify_url)) = task_alert else {
        return;
    };
    let AlertSink {
        key,
        tab,
        now,
        is_first_seen,
        cached_repos,
        session_id,
    } = sink;
    let task_id = tab
        .task
        .as_ref()
        .map_or(String::new(), |task| task.task_id.clone());
    let dedup_id = key.task_alert_dedup_id(&task_id, kind);
    let first = st.alert_dedup.insert(dedup_id.clone(), now) && !is_first_seen;
    if !first {
        return;
    }
    let repo_label = resolve_repo_label(st, key, tab, cached_repos, now);
    let (focused_visible, occluded) = focus_context(st, tab);
    let out = crate::notify_policy::decide(
        st,
        crate::notify_policy::NotifyRequest {
            kind: crate::notify_policy::kind_of(alert),
            repo: &repo_label,
            platform_id: &tab.browser,
            session_id: session_id.as_deref().unwrap_or(""),
            focused_visible,
            occluded,
            active: None,
        },
        now,
    );
    let policies = st.config.notifications.effective_policies();
    deliver_decided(
        st,
        &DecidedAlert {
            tab,
            alert,
            notify_url: &notify_url,
            alert_code: kind,
            repo_label: &repo_label,
            kind: crate::notify_policy::kind_of(alert),
            dedup_id: &dedup_id,
            now,
            session_id: session_id.as_deref(),
            focused_visible,
            occluded,
            // Resolved inside `deliver_decided` from the decision's
            // winning policy (M114 A2).
            sound_override: None,
        },
        out,
        &policies,
        ops,
    );
}
