//! M115 demo (`docs/milestones/M115.md`): the notification lifecycle end to
//! end over the daemon state — a delivery enters the bounded ledger under
//! its stable `(session, turn, kind)` identifier, then the focus, mute and
//! expiry triggers withdraw it through the notifier (the fake records the
//! add/withdraw sequence the real app channel turns into
//! `removeDeliveredNotifications`).

use braid_daemon::notification_lifecycle::{
    expire_stale, record_delivery, withdraw_for_repo, withdraw_for_tab,
};
use braid_platform::{AlertKind, FakePlatform, NotificationPayload};
use tokio::sync::broadcast;

fn main() -> anyhow::Result<()> {
    let fake = std::sync::Arc::new(FakePlatform::new());
    let (tx, _) = broadcast::channel(8);
    let mut st = braid_daemon::state::DaemonState::new(
        braid_model::BraidConfig::default(),
        tx,
        fake.handles(),
    );

    // One delivered attention banner: the daemon-stamped identity enters
    // the ledger (update-in-place: a re-notify under the same id replaces
    // the banner, never stacks one).
    let payload = NotificationPayload {
        repo_name: "demo".to_string(),
        browser: "chrome".to_string(),
        window_id: 301,
        tab_id: 402,
        url: "https://chat.example/c/abc".to_string(),
        kind: AlertKind::NeedsAttention,
        raw_title: "review ready".to_string(),
        session_id: Some("web:chrome|default|conv-1".to_string()),
        identifier: "session|web:chrome|default|conv-1|2|needs_attention".to_string(),
        ..NotificationPayload::default()
    };
    record_delivery(&mut st, &payload, 1_000);
    println!(
        "delivered -> ledger holds {} live notification(s)",
        st.notification_ledger.len()
    );

    // A1: the focus trigger withdraws the tab's banners.
    withdraw_for_tab(&mut st, "chrome", 301, 402);
    println!(
        "focus      -> {:?}",
        fake.notifier
            .withdrawn()
            .into_iter()
            .map(|w| (w.reason.as_str(), w.identifiers))
            .collect::<Vec<_>>()
    );

    // T2: a transient banner expires past the configured window.
    let mut transient = payload.clone();
    transient.kind = AlertKind::ZipReady;
    transient.identifier = "session|web:chrome|default|conv-1|2|zip_ready".to_string();
    record_delivery(&mut st, &transient, 2_000);
    st.config.notifications.lifecycle.expire_transient_ms = 5_000;
    expire_stale(&mut st, 8_000);
    println!(
        "expired    -> {:?}",
        fake.notifier
            .withdrawn()
            .into_iter()
            .map(|w| (w.reason.as_str(), w.identifiers))
            .collect::<Vec<_>>()
    );

    // T1: the mute trigger clears whatever is still live for the repo.
    record_delivery(&mut st, &payload, 9_000);
    withdraw_for_repo(&mut st, "demo");
    println!(
        "mute       -> ledger now holds {} live notification(s)",
        st.notification_ledger.len()
    );
    Ok(())
}
