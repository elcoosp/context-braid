//! The `permissions.describe` wire types (M97, `docs/milestones/M97.md`:
//! "One place that explains, requests and verifies every system permission
//! and what degrades without it"): the permissions center's honest read
//! over the M60 `PermissionManager` seam — per-permission status, why the
//! cockpit needs it, the documented reduced-mode behaviour (A2) and the
//! System Settings deep link the Grant button opens, plus the T2
//! stale-grant flag. Read scope like `config.get`; additive to the
//! catalogue (an older daemon answers `E3002` and the center degrades to
//! `doctor`'s CLI output, M23's drift discipline).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `permissions.describe` params: the whole center is one read, no knobs —
/// a partial permission answer would be a guess about what still works
/// (INV-15).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct PermissionsDescribeParams {}

/// A permission the cockpit depends on (the M60 `PermissionKind` catalogue
/// on the wire — one row per pane the center renders): `accessibility` is
/// the `AXIsProcessTrusted` preflight (AX window title reads),
/// `screen_recording` the `CGPreflightScreenCaptureAccess` preflight
/// (`kCGWindowName` reads during window enumeration) and `notifications`
/// the M111 T3 `UNUserNotificationCenter` authorization state every alert
/// path needs. Variants carry no per-variant doc: the Swift emitter renders
/// the flat string enum, and a per-variant doc would split the projection
/// into a `oneOf` of consts (the `ConfigSectionLayer` convention).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    Accessibility,
    ScreenRecording,
    Notifications,
}

/// The honest tri-state of one permission (M60 A1, INV-15): `unknown` is
/// distinct from granted and denied — a probe that cannot answer is never
/// reported as either. Variants carry no per-variant doc (the
/// `ConfigSectionLayer` convention: the Swift emitter renders the flat
/// string enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    Granted,
    Denied,
    Unknown,
}

/// One permission row of the center (M97 T1): the status, why the cockpit
/// needs it, the documented reduced-mode behaviour (A2), the doctor remedy
/// key and the `x-apple.systempreferences:` deep link the Grant button
/// opens. `stale` is T2's "granted but stale after update" flag — positive
/// evidence only (a grant observed before the last applied update), never
/// pessimism (INV-15).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PermissionEntry {
    /// Which TCC pane this row is.
    pub kind: PermissionKind,
    /// The tri-state the probe answered this run.
    pub state: PermissionState,
    /// Why the cockpit needs this permission (the doctor-evidence
    /// convention: one English sentence the center renders verbatim).
    pub why: String,
    /// What stops working without it — the documented reduced-mode
    /// behaviour (A2), one sentence per degraded surface.
    pub degrades: Vec<String>,
    /// The doctor remedy key (`remedy.tcc.*`) — the stale case answers the
    /// re-grant remedy, the rest the kind's own grant remedy.
    pub guidance_key: String,
    /// The `x-apple.systempreferences:` deep link to this kind's pane.
    pub deep_link: String,
    /// T2: the grant was last confirmed before the latest applied update —
    /// the re-sign may have reset it; guide re-grant.
    pub stale: bool,
}

/// `permissions.describe` result: every tracked permission with the live
/// probe answer. Every call re-probes (A1's live re-check — the app calls
/// it on return and the 2 s window is the activation hook, so no cached
/// state is ever served) and `checked_at_ms` stamps the probe run.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PermissionsDescribeResult {
    /// Epoch milliseconds of the probe run that produced this answer.
    pub checked_at_ms: u64,
    /// One row per tracked permission, sorted by kind — a stable catalogue
    /// the center walks.
    pub permissions: Vec<PermissionEntry>,
}
