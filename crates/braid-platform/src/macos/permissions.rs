//! The macOS TCC permission probe (M60 T1, `docs/milestones/M60.md`):
//! honest tri-state answers from `AXIsProcessTrusted` and
//! `CGPreflightScreenCaptureAccess`. Both system calls answer granted or
//! denied; `Unknown` is reserved for the fake probe's unscripted kinds and
//! for platforms where the calls do not exist (INV-15: never guess).

use crate::macos::{ax, cg};
use crate::permissions::{PermissionKind, PermissionState};
use crate::traits::PermissionProbe;

/// The ApplicationServices + CoreGraphics preflight-backed probe.
pub struct MacPermissionProbe;

impl PermissionProbe for MacPermissionProbe {
    fn state(&self, kind: PermissionKind) -> PermissionState {
        let granted = match kind {
            PermissionKind::Accessibility => ax::accessibility_granted(),
            // `CGPreflightScreenCaptureAccess` returns false for both "not
            // yet prompted" and "denied"; the remediation (open the TCC
            // pane) is identical, so reporting Denied is honest and
            // actionable either way.
            PermissionKind::ScreenRecording => cg::screen_capture_granted(),
        };
        if granted {
            PermissionState::Granted
        } else {
            PermissionState::Denied
        }
    }
}
