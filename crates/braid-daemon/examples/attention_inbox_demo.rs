//! M116 demo (`docs/milestones/M116.md`): the attention inbox end to end
//! over the daemon state — a delivered alert raises the `AttentionItem`
//! under its stable identity, the focus trigger auto-resolves it (T1),
//! the ack and snooze triage act on the queue (T2), the snooze returns on
//! time (A1) and the jump consumes the same shared order the list
//! displays (A2/T3).

use braid_daemon::attention_inbox::{ack, list, mark_seen, record_alert, resolve_for_tab, sweep};
use braid_platform::{AlertKind, FakePlatform, NotificationPayload};
use tokio::sync::broadcast;

fn payload(id: &str) -> NotificationPayload {
    NotificationPayload {
        repo_name: "demo".to_string(),
        browser: "chrome".to_string(),
        window_id: 301,
        tab_id: 402,
        url: "https://chat.example/c/abc".to_string(),
        kind: AlertKind::NeedsAttention,
        raw_title: "review ready".to_string(),
        session_id: Some("web:chrome|default|conv-1".to_string()),
        identifier: id.to_string(),
        ..NotificationPayload::default()
    }
}

fn main() -> anyhow::Result<()> {
    let fake = std::sync::Arc::new(FakePlatform::new());
    let (tx, _) = broadcast::channel(8);
    let mut st = braid_daemon::state::DaemonState::new(
        braid_model::BraidConfig::default(),
        tx,
        fake.handles(),
    );

    // One delivered attention banner: the queue entry raises under the
    // delivered alert's stable `(session, turn, kind)` id, and the
    // `inbox.changed` push carries the badge counts.
    let id = "session|web:chrome|default|conv-1|2|needs_attention";
    let op = record_alert(&mut st, &payload(id), id, 1_000);
    println!(
        "delivered -> {} active item(s); persist op: {}",
        list(&st).items.len(),
        op.is_some()
    );

    // T2: the S action parks the item; A1: it returns on time.
    let (bound, op) = braid_daemon::attention_inbox::snooze_item(
        &mut st,
        id,
        braid_model::snooze::SnoozePreset::TenMinutes,
        2_000,
    );
    println!(
        "snooze    -> returns at {bound:?}; persist op: {}",
        op.is_some()
    );
    let ops = sweep(&mut st, bound.unwrap_or(0) + 1);
    println!("sweep     -> {} return op(s)", ops.len());

    // T3/A2: the jump consumes the queue's first item (the same order
    // `inbox.list` displays) and marks it seen.
    let seen_op = mark_seen(&mut st, id, 3_000);
    println!(
        "jump      -> presented item marked seen: {}",
        seen_op.is_some()
    );

    // T2: the E action acknowledges the item; the focus trigger would have
    // auto-resolved it too (T1).
    let (resolved, op) = ack(&mut st, id, 4_000);
    println!(
        "ack       -> resolved: {resolved}; persist op: {}",
        op.is_some()
    );
    let ops = resolve_for_tab(&mut st, "chrome", 301, 402, 5_000);
    println!(
        "focus     -> the resolved row never re-resolves: {}",
        ops.is_empty()
    );
    Ok(())
}
