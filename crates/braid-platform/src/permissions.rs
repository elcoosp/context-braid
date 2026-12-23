//! The permission manager (M60 T1, `docs/milestones/M60.md`): one
//! permission-aware service that turns the scattered `AXIsProcessTrusted` /
//! screen-capture preflight answers into an honest tri-state snapshot with
//! observers, re-check timing and remediation deep links.
//!
//! Plan contract: **T1** "Implement `PermissionManager` (state, observers,
//! re-check on app activation, deep-links to the right System Settings pane)
//! and surface states to UIs and `doctor`." The macOS probe implementation
//! lives in `crate::macos::permissions`; tests script the fake probe
//! (`crate::fake::FakePermissionProbe`).
//!
//! Honesty bar (INV-15): `Unknown` is a distinct state — a probe that cannot
//! answer is never reported as granted or denied, and UIs never guess.

use crate::traits::{Clock, PermissionProbe};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// A permission the cockpit depends on (M60 T1). Each kind maps to one TCC
/// pane (notifications: the System Settings → Notifications pane via the
/// `UNUserNotificationCenter` state, M111 T3) and one doctor check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PermissionKind {
    /// Accessibility (`AXIsProcessTrusted`) — AX window title reads.
    Accessibility,
    /// Screen Recording (`CGPreflightScreenCaptureAccess`) — `kCGWindowName`
    /// reads during CoreGraphics window enumeration.
    ScreenRecording,
    /// Notifications (M111 T3): the `UNUserNotificationCenter` authorization
    /// state every alert path needs; the tri-state maps
    /// `notDetermined` → unknown honestly.
    Notifications,
}

impl PermissionKind {
    /// The doctor check id that surfaces this kind (M16 T2 shape).
    #[must_use]
    pub fn check_id(self) -> &'static str {
        match self {
            Self::Accessibility => "tcc.accessibility",
            Self::ScreenRecording => "tcc.screen_capture",
            Self::Notifications => "notifications.authorization",
        }
    }
}

/// The honest state of one permission (M60 A1 "precise guidance": the UI
/// distinguishes granted / denied / unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionState {
    /// The user granted the permission.
    Granted,
    /// The user (or MDM) denied the permission.
    Denied,
    /// The probe cannot answer on this platform — never guessed (INV-15).
    Unknown,
}

/// Point-in-time answer for every tracked permission.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionSnapshot {
    checked_at_ms: u64,
    states: BTreeMap<PermissionKind, PermissionState>,
}

impl PermissionSnapshot {
    /// The state of `kind` in this snapshot (default [`PermissionState::Unknown`]).
    #[must_use]
    pub fn state(&self, kind: PermissionKind) -> PermissionState {
        self.states
            .get(&kind)
            .copied()
            .unwrap_or(PermissionState::Unknown)
    }

    /// Epoch milliseconds of the probe run that produced this snapshot.
    #[must_use]
    pub fn checked_at_ms(&self) -> u64 {
        self.checked_at_ms
    }

    /// Kinds whose state differs between `previous` and `self`, in kind
    /// order — the observer notification set.
    #[must_use]
    pub fn changed_since(&self, previous: &PermissionSnapshot) -> Vec<PermissionKind> {
        [
            PermissionKind::Accessibility,
            PermissionKind::ScreenRecording,
        ]
        .into_iter()
        .filter(|kind| self.state(*kind) != previous.state(*kind))
        .collect()
    }
}

/// Slotted into the manager by UIs/tests that must react to transitions
/// (M60 T1 "observers").
pub trait PermissionObserver: Send + Sync {
    /// Called once per changed kind per [`PermissionManager::refresh`] that
    /// observed a transition.
    fn permission_changed(&self, kind: PermissionKind, old: PermissionState, new: PermissionState);
}

/// One remediation step for a denied/unknown permission: the localized
/// guidance key (into the M16 remedy catalogue) plus the deep link to the
/// matching System Settings pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Remediation {
    /// Key into the doctor remedy catalogue (`remedy.tcc.*`).
    pub guidance_key: &'static str,
    /// `x-apple.systempreferences:` deep link to the right TCC pane.
    pub deep_link: &'static str,
}

/// Re-checks permissions, diffs transitions, and hands out remediation
/// (M60 T1). Cheap to share behind an `Arc`.
pub struct PermissionManager {
    probe: Arc<dyn PermissionProbe>,
    clock: Arc<dyn Clock>,
    observers: Mutex<Vec<Arc<dyn PermissionObserver>>>,
    last: Mutex<Option<PermissionSnapshot>>,
}

impl PermissionManager {
    /// A manager over `probe`; the platform bundle supplies the real probe
    /// on macOS and the scriptable fake elsewhere.
    #[must_use]
    pub fn new(probe: Arc<dyn PermissionProbe>, clock: Arc<dyn Clock>) -> Self {
        Self {
            probe,
            clock,
            observers: Mutex::new(Vec::new()),
            last: Mutex::new(None),
        }
    }

    /// Registers an observer for transition notifications.
    pub fn register_observer(&self, observer: Arc<dyn PermissionObserver>) {
        if let Ok(mut guard) = self.observers.lock() {
            guard.push(observer);
        }
    }

    /// Re-probes every kind now — the "re-check on app activation" entry
    /// point — stores the snapshot and notifies observers of transitions.
    #[must_use]
    pub fn refresh(&self) -> PermissionSnapshot {
        let mut states = BTreeMap::new();
        for kind in [
            PermissionKind::Accessibility,
            PermissionKind::ScreenRecording,
            PermissionKind::Notifications,
        ] {
            states.insert(kind, self.probe.state(kind));
        }
        let snapshot = PermissionSnapshot {
            checked_at_ms: self.clock.now_millis(),
            states,
        };
        let previous = match self.last.lock() {
            Ok(mut guard) => guard.replace(snapshot.clone()),
            Err(_) => None,
        };
        if let Some(previous) = previous {
            for kind in snapshot.changed_since(&previous) {
                self.notify(kind, previous.state(kind), snapshot.state(kind));
            }
        }
        snapshot
    }

    /// The last refreshed snapshot without re-probing (UIs read this).
    #[must_use]
    pub fn snapshot(&self) -> Option<PermissionSnapshot> {
        match self.last.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => None,
        }
    }

    /// The remediation for `kind`: guidance key + System Settings deep link
    /// (M60 T1 "deep-links to the right System Settings pane").
    #[must_use]
    pub fn remediation(kind: PermissionKind) -> Remediation {
        match kind {
            PermissionKind::Accessibility => Remediation {
                guidance_key: "remedy.tcc.accessibility",
                deep_link: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
            },
            PermissionKind::ScreenRecording => Remediation {
                guidance_key: "remedy.tcc.screen_capture",
                deep_link: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
            },
            // M111 T3: the notification authorization lives in its own
            // System Settings pane (not TCC), surfaced by the same center.
            PermissionKind::Notifications => Remediation {
                guidance_key: "remedy.notifications.auth",
                deep_link: "x-apple.systempreferences:com.apple.preference.notifications",
            },
        }
    }

    fn notify(&self, kind: PermissionKind, old: PermissionState, new: PermissionState) {
        if let Ok(guard) = self.observers.lock() {
            for observer in &*guard {
                observer.permission_changed(kind, old, new);
            }
        }
    }
}
