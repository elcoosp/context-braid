// `PermissionsState.swift` — the pure derivation behind the permissions
// center (M97, `docs/milestones/M97.md`).
//
// The state carries the daemon's honest probe answer: one row per tracked
// permission with its tri-state, why the cockpit needs it, the documented
// reduced-mode behaviour (A2), the System Settings deep link the Grant
// button opens and the T2 stale-grant flag. Nothing here guesses (INV-15):
// `unknown` is a distinct state rendered as such, and a permission the
// describe did not answer stays out of the rows — the center never
// pretends a probe run exists before the daemon answers one.

import BraidClient
import Foundation

/// One permission row of the center (the wire's `PermissionEntry` with the
/// render-ready labels folded in).
public struct PermissionRow: Identifiable, Equatable, Sendable {
    /// The wire kind (`accessibility`, `screen_recording`).
    public let kind: String
    /// The tri-state the probe answered this run (`granted`/`denied`/
    /// `unknown` — rendered raw, like the layer names, INV-15).
    public let state: String
    /// Why the cockpit needs this permission (the daemon's T1 sentence).
    public let why: String
    /// What stops working without it (the documented reduced-mode
    /// behaviour, A2).
    public let degrades: [String]
    /// The doctor remedy key (`remedy.tcc.*`) — the stale case answers the
    /// re-grant remedy.
    public let guidanceKey: String
    /// The `x-apple.systempreferences:` deep link the Grant button opens.
    public let deepLink: String
    /// T2: the grant was last confirmed before the latest applied update.
    public let stale: Bool

    public var id: String { kind }

    /// The row's status label (plain English, the app's string convention).
    public var statusTitle: String {
        switch state {
        case "granted": "Granted"
        case "denied": "Denied"
        default: "Unknown"
        }
    }

    /// Whether the row needs the user's attention (denied or stale) — the
    /// honest attention list, no guesses.
    public var needsAttention: Bool { state != "granted" || stale }
}

/// The center's derived state: the rows plus the probe-run stamp.
public struct PermissionsState: Equatable, Sendable {
    /// One row per tracked permission, in the daemon's stable kind order.
    public let rows: [PermissionRow]
    /// Epoch millis of the probe run that produced this answer (A1's
    /// freshness stamp).
    public let checkedAtMs: UInt64

    /// The honest empty state (no probe run answered yet).
    public static let empty = PermissionsState(rows: [], checkedAtMs: 0)

    /// Rows needing the user's attention (denied or stale), kind order.
    public var attentionRows: [PermissionRow] {
        rows.filter(\.needsAttention)
    }
}

/// The pure fold from the wire answer to the render state.
public enum PermissionsDerivation {
    /// Folds one `permissions.describe` answer into the center's rows —
    /// the daemon's answer is the truth, nothing reorders or drops (a
    /// permission the daemon does not track is not a permission the
    /// cockpit depends on).
    public static func derive(_ result: PermissionsDescribeResult) -> PermissionsState {
        PermissionsState(
            rows: result.permissions.map { entry in
                PermissionRow(
                    kind: entry.kind.rawValue,
                    state: entry.state.rawValue,
                    why: entry.why,
                    degrades: entry.degrades,
                    guidanceKey: entry.guidance_key,
                    deepLink: entry.deep_link,
                    stale: entry.stale
                )
            },
            checkedAtMs: result.checked_at_ms
        )
    }
}
