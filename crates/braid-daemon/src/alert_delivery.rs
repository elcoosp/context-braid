//! The shared notification-delivery tail (M13 T2; M43 T3): repo label via
//! the matcher (the M43 task hints decide first, A2), mute and focused-tab
//! suppression, then the platform notification. Extracted from `sync` to
//! keep both functions under the M1 A3 line budget; the sink structs bundle
//! per-tab identity so the helpers stay under the pedantic arity limit and
//! the burst reads the clock exactly once.

use crate::session::TabKey;
use crate::state::DaemonState;
use braid_model::TabContextPayload;
use braid_store::WriteOp;

/// Outcome of the pure alert decision for one synced tab (re-exported from
/// [`crate::sync`] so both delivery halves share the decision type).
use crate::sync::{AlertContext, AlertDecision, deliver_alert};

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

/// M13 T2/A2 + H-047/H-071: the status-alert delivery half — the stable
/// `(tab, turn, kind)` dedup id, the mirror op and the tab-URL notification.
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
    let dedup_id = session_id.map_or_else(
        || key.alert_dedup_id(decision.turn_epoch, decision.kind),
        |session_id| {
            crate::agent_sessions::session_alert_dedup_id(
                &session_id,
                decision.turn_epoch,
                decision.kind,
            )
        },
    );
    if st.alert_dedup.insert(dedup_id.clone(), now) && !is_first_seen {
        ops.push(WriteOp::RecordNotification {
            dedup_key: dedup_id,
            kind: i64::from(decision.kind),
            at_ms: now,
        });
        deliver_alert(
            st,
            AlertContext {
                key,
                tab,
                alert: decision.alert,
                notify_url: tab.url.clone(),
                now,
            },
            cached_repos,
        );
    }
}

/// M43 T3: the task-alert delivery half — dedup keyed by the task id
/// (INV-14) and the PR-deep-link notification (A1).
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
        session_id: _,
    } = sink;
    let task_id = tab
        .task
        .as_ref()
        .map_or(String::new(), |task| task.task_id.clone());
    let dedup_id = key.task_alert_dedup_id(&task_id, kind);
    if st.alert_dedup.insert(dedup_id.clone(), now) && !is_first_seen {
        ops.push(WriteOp::RecordNotification {
            dedup_key: dedup_id,
            kind: i64::from(kind),
            at_ms: now,
        });
        deliver_alert(
            st,
            AlertContext {
                key,
                tab,
                alert,
                notify_url,
                now,
            },
            cached_repos,
        );
    }
}
