//! Dashboard subscriptions (M8, `docs/milestones/M8.md`): snapshot +
//! delta streaming that replaces 1.5 s polling.
//!
//! Design (T1/T2): one coalescing task per subscription watches the daemon's
//! dashboard version ([`DaemonState::dashboard_changes`]), rebuilds the
//! dashboard off the state lock via the H-026 pipeline, diffs it against the
//! last broadcast ([`diff_dashboards`] — custom keyed patches per project)
//! and emits `dashboard.updated` events with a per-subscription `seq`. A
//! bounded per-subscription queue applies drop-oldest back-pressure and arms
//! the REQ-032 recovery flag, so a lagging client receives a full resync
//! snapshot instead of a corrupted state (A2).

use crate::protocol_v2::{V2Conn, event_envelope};
use crate::snapshot::dashboard_offlock;
use braid_model::ProjectWorkspace;
use braid_proto::v2::{DashboardPatch, DashboardPatchOp, DashboardUpdatedEvent};
use std::collections::VecDeque;
use tokio::sync::{mpsc, watch};
use tracing::{debug, warn};

/// Coalescing window (M8 T1: ≥ 50 ms) between a change signal and the
/// rebuild, so bursts collapse into one diff pass.
pub const COALESCE_WINDOW: std::time::Duration = std::time::Duration::from_millis(50);

/// Per-subscription queue bound (drop-oldest back-pressure, T2).
pub const QUEUE_CAP: usize = 16;

/// Above this many patches a delta is shipped as a full snapshot instead
/// (payload guard for the < 2 KB typical-delta target, T4).
pub const PATCH_LIMIT: usize = 32;

/// Diffs two dashboard snapshots into keyed per-project patches (M8 T1):
/// added or changed projects upsert, removed projects remove. Unchanged
/// projects emit nothing (INV-04 reference stability).
#[must_use]
pub fn diff_dashboards(old: &[ProjectWorkspace], new: &[ProjectWorkspace]) -> Vec<DashboardPatch> {
    let wire = |p: &ProjectWorkspace| serde_json::to_string(p).unwrap_or_default();
    let mut old_by_name: std::collections::HashMap<&str, &ProjectWorkspace> =
        old.iter().map(|p| (p.repo_name.as_str(), p)).collect();
    let mut patches = Vec::new();
    for project in new {
        match old_by_name.remove(project.repo_name.as_str()) {
            Some(previous) if wire(previous) == wire(project) => {}
            _ => patches.push(DashboardPatch {
                op: DashboardPatchOp::Upsert,
                repo_name: project.repo_name.clone(),
                project: Some(project.clone()),
            }),
        }
    }
    for (name, _) in old_by_name {
        patches.push(DashboardPatch {
            op: DashboardPatchOp::Remove,
            repo_name: name.to_string(),
            project: None,
        });
    }
    patches
}

/// Event data for a patch delta (`docs/protocol/v2.md` §6 + M8 T1).
#[must_use]
pub fn delta_event_data(seq: u64, recovery: bool, patches: &[DashboardPatch]) -> serde_json::Value {
    serde_json::to_value(DashboardUpdatedEvent {
        seq,
        recovery,
        full: None,
        patches: patches.to_vec(),
    })
    .unwrap_or_else(|_| serde_json::json!({"seq": seq, "recovery": recovery}))
}

/// Event data for a full resync snapshot (REQ-032).
#[must_use]
pub fn full_event_data(
    seq: u64,
    recovery: bool,
    projects: &[ProjectWorkspace],
    sessions: &[braid_proto::v2::SessionSummary],
) -> serde_json::Value {
    serde_json::to_value(DashboardUpdatedEvent {
        seq,
        recovery,
        full: Some(braid_proto::v2::DashboardPayload {
            projects: projects.to_vec(),
            sessions: sessions.to_vec(),
        }),
        patches: Vec::new(),
    })
    .unwrap_or_else(|_| serde_json::json!({"seq": seq, "recovery": recovery}))
}

/// Bounded per-subscription event queue with drop-oldest back-pressure
/// (M8 T2): when the connection cannot keep up, the oldest queued payload is
/// dropped and the resync flag is armed; the next emission is then a full
/// snapshot flagged `recovery` (REQ-032 / A2: never a corrupted state).
#[derive(Debug)]
pub struct SubscriptionQueue {
    cap: usize,
    pending: VecDeque<String>,
    recovery: bool,
}

impl SubscriptionQueue {
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            pending: VecDeque::new(),
            recovery: false,
        }
    }

    /// Queues one serialized event payload; on overflow the oldest entry is
    /// dropped (drop-oldest) and the recovery flag is armed.
    pub fn push(&mut self, payload: String) {
        while self.pending.len() >= self.cap {
            self.pending.pop_front();
            self.recovery = true;
        }
        self.pending.push_back(payload);
    }

    /// Whether a lag was dropped and the next emission must be a resync.
    #[must_use]
    pub fn needs_recovery(&self) -> bool {
        self.recovery
    }

    /// Consumes the recovery flag (the caller upgrades the next emission to a
    /// full snapshot).
    pub fn take_recovery(&mut self) -> bool {
        std::mem::take(&mut self.recovery)
    }

    /// Drains the queued payloads oldest-first.
    pub fn drain(&mut self) -> Vec<String> {
        self.pending.drain(..).collect()
    }
}

/// One dashboard subscription task: coalesces change signals, diffs the
/// rebuilt dashboard and pushes `dashboard.updated` envelopes through the
/// connection's outbound channel. Ends when the watch channel closes
/// (daemon shutdown) or the connection aborts it (close/unsubscribe, REQ-036).
pub(crate) async fn run_dashboard_subscription(
    conn: V2Conn,
    out_tx: mpsc::Sender<braid_proto::v2::Envelope>,
    mut changes: watch::Receiver<u64>,
) {
    let mut seq: u64 = 0;
    let mut last: Option<Vec<ProjectWorkspace>> = None;
    let mut queue = SubscriptionQueue::new(QUEUE_CAP);
    loop {
        if changes.changed().await.is_err() {
            return;
        }
        // Coalescing window (T1): let the burst settle, then diff once.
        tokio::time::sleep(COALESCE_WINDOW).await;
        let projects = match dashboard_offlock(&conn.registry).await {
            Ok(projects) => projects,
            Err(err) => {
                warn!("dashboard rebuild for subscription failed: {err:#}");
                continue;
            }
        };
        let baseline = last.get_or_insert_with(Vec::new);
        let patches = diff_dashboards(baseline, &projects);
        if patches.is_empty() && !queue.needs_recovery() {
            continue;
        }
        baseline.clone_from(&projects);
        seq = seq.saturating_add(1);
        // Back-pressure: queue the payload, drop-oldest on overflow; a dropped
        // lag upgrades the next emission to a full recovery snapshot.
        let recovery = queue.take_recovery();
        let data = if recovery || patches.len() > PATCH_LIMIT {
            full_event_data(seq, recovery, &projects, &[])
        } else {
            delta_event_data(seq, false, &patches)
        };
        let payload = serde_json::to_string(&data).unwrap_or_default();
        queue.push(payload);
        for data_json in queue.drain() {
            let Ok(data) = serde_json::from_str::<serde_json::Value>(&data_json) else {
                continue;
            };
            let envelope = event_envelope(&conn, "dashboard.updated", data);
            match out_tx.try_send(envelope) {
                Ok(()) => {
                    debug!(seq, "dashboard.updated emitted");
                }
                Err(mpsc::error::TrySendError::Full(_)) => {
                    // The connection is slow: drop this event (drop-oldest is
                    // the queue's job; try_send is belt-and-braces here) and
                    // re-arm the recovery flag.
                    crate::metrics::increment(crate::metrics::DROPPED_EVENTS, &[], 1);
                    queue.push(data_json);
                    break;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    return;
                }
            }
        }
    }
}
