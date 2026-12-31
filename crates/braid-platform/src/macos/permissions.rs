//! The macOS TCC permission probe (M60 T1, `docs/milestones/M60.md`):
//! honest tri-state answers from `AXIsProcessTrusted` and
//! `CGPreflightScreenCaptureAccess`. Both system calls answer granted or
//! denied; `Unknown` is reserved for the fake probe's unscripted kinds, the
//! M111 notification round trip before the user has been prompted, and
//! platforms where the calls do not exist (INV-15: never guess).

use crate::macos::{ax, cg, notify};
use crate::permissions::{PermissionKind, PermissionState};
use crate::traits::PermissionProbe;

/// The `ApplicationServices` + CoreGraphics preflight-backed probe, plus the
/// M111 T3 notification-authorization round trip
/// (`UNUserNotificationCenter.getNotificationSettings`).
pub struct MacPermissionProbe;

impl PermissionProbe for MacPermissionProbe {
    fn state(&self, kind: PermissionKind) -> PermissionState {
        match kind {
            PermissionKind::Accessibility => {
                if ax::accessibility_granted() {
                    PermissionState::Granted
                } else {
                    PermissionState::Denied
                }
            }
            // `CGPreflightScreenCaptureAccess` returns false for both "not
            // yet prompted" and "denied"; the remediation (open the TCC
            // pane) is identical, so reporting Denied is honest and
            // actionable either way.
            PermissionKind::ScreenRecording => {
                if cg::screen_capture_granted() {
                    PermissionState::Granted
                } else {
                    PermissionState::Denied
                }
            }
            // M111 T3: a real settings round trip with the honest tri-state
            // (`notDetermined` maps to Unknown, never to Denied).
            PermissionKind::Notifications => notify::notification_authorization_state(),
        }
    }
}
