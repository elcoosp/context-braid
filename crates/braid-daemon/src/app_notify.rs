//! M111 slice 1 (`docs/milestones/M111.md`): the app-first notification
//! routing. The daemon wraps the platform [`Notifier`] with the decision T1
//! describes: while an app connection is subscribed (the authenticated
//! client channel, `notify.subscribe`), the delivery rides it as a
//! `notify.deliver` push; only when no app is subscribed does the platform
//! notifier fire — the macOS helper socket / headless one-shot launch, the
//! pre-M111 transport. The split is counted in the M17 metric catalogue so
//! the honest delivery state is observable (INV-15), and a push that cannot
//! be broadcast (no receiver, serialization failure) still reaches the
//! helper: an alert is never silently dropped (INV-14).

use braid_platform::{NotificationPayload, Notifier};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::broadcast;

/// The broadcast discriminator the §7 push pump maps to the `notify.deliver`
/// event (the `type`-tagged payload convention the legacy subscriptions
/// share).
pub const NOTIFY_DELIVER_PAYLOAD_TYPE: &str = "notify_deliver";

/// The broadcast payload the routing notifier publishes. `payload` carries
/// the serialized [`NotificationPayload`] verbatim so the wire shape equals
/// the helper socket's JSON line — one parse shape for both transports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotifyDeliveryPush {
    /// The `type` discriminator (see [`NOTIFY_DELIVER_PAYLOAD_TYPE`]).
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// The notification payload the app renders.
    pub payload: NotificationPayload,
}

/// Wraps the platform [`Notifier`] with the M111 T1 routing decision: the
/// authenticated app channel first, the helper fallback only when no app is
/// subscribed. Installed in `Daemon::build` — the single seam every daemon
/// notification path (the M110 policy tail, digest flushes, escalations)
/// already drives.
pub struct AppDeliveryNotifier {
    inner: Arc<dyn Notifier>,
    push_tx: broadcast::Sender<String>,
    app_clients: Arc<AtomicUsize>,
}

impl AppDeliveryNotifier {
    /// Bundles the wrapped notifier with the push broadcast and the live
    /// subscriber counter (the [`RegistryHandle`] field the connection loop
    /// keeps updated).
    #[must_use]
    pub fn new(
        inner: Arc<dyn Notifier>,
        push_tx: broadcast::Sender<String>,
        app_clients: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            inner,
            push_tx,
            app_clients,
        }
    }
}

impl Notifier for AppDeliveryNotifier {
    fn notify(&self, payload: &NotificationPayload) {
        if self.app_clients.load(Ordering::Acquire) > 0 {
            let push = NotifyDeliveryPush {
                kind: NOTIFY_DELIVER_PAYLOAD_TYPE,
                payload: payload.clone(),
            };
            match serde_json::to_string(&push) {
                Ok(line) => {
                    // Bounded broadcast: pump lag is recovered by REQ-034's
                    // resync contract. A send failure means no receiver
                    // (transient subscribe/close race) — fall through to the
                    // helper so the alert still lands (INV-14).
                    if self.push_tx.send(line).is_ok() {
                        crate::metrics::increment(crate::metrics::NOTIFY_APP_DELIVERY, &[], 1);
                        return;
                    }
                }
                Err(err) => {
                    tracing::warn!("notify.deliver serialization failed: {err}");
                }
            }
        }
        self.inner.notify(payload);
        crate::metrics::increment(crate::metrics::NOTIFY_HELPER_FALLBACK, &[], 1);
    }
}

#[cfg(test)]
mod tests {
    use super::{AppDeliveryNotifier, NOTIFY_DELIVER_PAYLOAD_TYPE};
    use braid_platform::{AlertKind, FakeNotifier, NotificationPayload, Notifier};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::broadcast;

    fn payload() -> NotificationPayload {
        NotificationPayload {
            repo_name: "Workspace".to_string(),
            browser: "chrome".to_string(),
            window_id: 301,
            tab_id: 402,
            url: "https://chat.example/c/abc123".to_string(),
            kind: AlertKind::NeedsAttention,
            raw_title: "agent".to_string(),
            ..NotificationPayload::default()
        }
    }

    #[test]
    fn subscribed_app_receives_the_push_and_helper_stays_silent() {
        let (push_tx, mut push_rx) = broadcast::channel::<String>(8);
        let helper = Arc::new(FakeNotifier::default());
        let clients = Arc::new(AtomicUsize::new(1));
        let notifier = AppDeliveryNotifier::new(
            Arc::clone(&helper) as Arc<dyn Notifier>,
            push_tx,
            Arc::clone(&clients),
        );
        notifier.notify(&payload());
        assert!(
            helper.recorded().is_empty(),
            "helper skipped on the channel"
        );
        let line = push_rx.try_recv().expect("the push was broadcast");
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["type"], NOTIFY_DELIVER_PAYLOAD_TYPE);
        assert_eq!(value["payload"]["kind"], "needs_attention");
        assert_eq!(value["payload"]["repo_name"], "Workspace");
    }

    #[test]
    fn no_subscriber_falls_back_to_the_helper() {
        let (push_tx, _push_rx) = broadcast::channel::<String>(8);
        let helper = Arc::new(FakeNotifier::default());
        let clients = Arc::new(AtomicUsize::new(0));
        let notifier = AppDeliveryNotifier::new(
            Arc::clone(&helper) as Arc<dyn Notifier>,
            push_tx,
            Arc::clone(&clients),
        );
        notifier.notify(&payload());
        assert_eq!(
            helper.recorded().len(),
            1,
            "the helper fallback fires with no app subscribed"
        );
        assert_eq!(clients.load(Ordering::Acquire), 0);
    }
}
