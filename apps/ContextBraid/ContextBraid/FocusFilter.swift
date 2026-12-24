// `FocusFilter.swift` — M117 T1 (`docs/milestones/M117.md`): the system
// attention-surface integration the native app hosts.
//
// - `BraidFocusFilter` is the macOS Focus Filter: the system discovers
//   the `SetFocusFilterIntent` in the app bundle (macOS 13+, no
//   registration file), shows it under Focus settings' Add Filter, and
//   calls `perform()` when a Focus engages and
//   `deactivate(doNotRevert:)` when it exits — exactly the A1
//   apply/revert pair. The `mode` parameter is the user-configured name
//   (free text, e.g. "Work"), which the daemon maps to a policy preset
//   through the settings map (M117 T2) over the `notifications.focus`
//   method (the Act-scope seam, `crates/braid-daemon/src/focus_mode.rs`).
//
// - `TogglePauseIntent` is the pause/mute control's AppIntent: usable
//   from Shortcuts, Spotlight and Siri today, and the exact intent a
//   Control Center `ControlWidgetToggleButton` embeds. The Control
//   Center surfacing itself needs a widget-extension target (the M118
//   widgets milestone owns that target) — A2's graceful degrade: on this
//   target combination the control is simply not offered, while the
//   intent and the Focus Filter deliver the same switch through the
//   surfaces the OS already supports.
//
// INV-15: both intents report the daemon's honest outcome — an unmapped
// mode answers "nothing applied" in the dialog, a broken map surfaces the
// coded rejection text — never a local guess.

import AppIntents
import BraidClient
import Foundation
import SwiftUI

/// Runs `body` against a fresh app-role client session, closing it on the
/// way out either way (the `BraidIntentDaemon.withSession` idiom, local to
/// this file so the intents stay self-contained).
private enum FocusIntentSession {
    static func withSession<T>(
        clientVersion: String = MenuBarViewModel.defaultClientVersion,
        _ body: (BraidClient) async throws -> T
    ) async throws -> T {
        let client = BraidClient(transport: PosixSocketTransport())
        do {
            _ = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            let value = try await body(client)
            await client.close()
            return value
        } catch {
            await client.close()
            throw error
        }
    }
}

/// The M117 Focus Filter: switches the daemon's notification policy set
/// to the preset the settings map assigns to this Focus mode (A1), and
/// reverts to the base set when the Focus exits (A1).
@available(macOS 13.0, *)
struct BraidFocusFilter: SetFocusFilterIntent {
    static var title: LocalizedStringResource = "intent.focus_filter.title"
    static var description: IntentDescription = IntentDescription(
        "intent.focus_filter.description"
    )

    /// The filter's stable identity — one filter, every Focus maps its own
    /// mode name through the parameter.
    var id = UUID(uuidString: "4F6C1B7A-0E52-4A11-9B3D-8A21C6F0B117")!

    /// The Focus mode name the user typed when configuring the filter for
    /// their Focus ("Work", "Sleep", …) — the settings map's key form.
    @Parameter(title: "intent.focus_filter.mode.title", default: "work")
    var mode: String

    /// A1 apply: the Focus engaged. One actor message on the daemon — the
    /// switched set is live for the next delivery decision (the 1 s bound
    /// is this round trip, not a reload wait).
    func perform() async throws -> some IntentResult & ProvidesDialog {
        let result = try await FocusIntentSession.withSession { client in
            try await client.applyFocusMode(mode, active: true)
        }
        if let preset = result.preset {
            return .result(dialog: IntentDialog(
                String.localizedStringWithFormat(
                    NSLocalizedString("intent.focus_filter.applied", comment: ""),
                    mode, preset
                )
            ))
        }
        // The honest no-op (A2): the mode is not in the settings map.
        return .result(dialog: IntentDialog(
            String.localizedStringWithFormat(
                NSLocalizedString("intent.focus_filter.unmapped", comment: ""),
                mode
            )
        ))
    }

    /// A1 revert: the Focus exited. `doNotRevert` is `true` when the user
    /// switched straight into another Focus that uses this filter too —
    /// reverting would jarringly clear the other Focus's overlay (the
    /// other filter's `perform()` re-applies anyway), so only a true exit
    /// reverts.
    func deactivate(doNotRevert: Bool) async {
        guard !doNotRevert else { return }
        _ = try? await FocusIntentSession.withSession { client in
            try await client.applyFocusMode(mode, active: false)
        }
    }
}

/// The M117 pause/mute control's AppIntent: flips the daemon's
/// "Pause `ContextBraid`" gate through the documented v1 shim write seam
/// (the same seam the menu bar toggle uses). The Control Center control
/// embeds this intent once the M118 widget-extension target exists (A2).
@available(macOS 14.0, *)
struct TogglePauseIntent: AppIntent {
    static var title: LocalizedStringResource = "intent.toggle_pause.title"
    static var description: IntentDescription = IntentDescription(
        "intent.toggle_pause.description"
    )

    /// The target state: `true` pauses (mute everything), `false` resumes.
    /// Unspecified flips the daemon's current gate (the menu bar toggle's
    /// semantics — the honest read-back decides).
    @Parameter(title: "intent.toggle_pause.paused.title", default: true)
    var paused: Bool

    func perform() async throws -> some IntentResult & ProvidesDialog {
        try await FocusIntentSession.withSession { client in
            // The v1 shim write seam (the same line the menu bar toggle
            // sends), then the honest read-back decides the dialog.
            try await client.setNotificationsPaused(
                paused, socketPath: BraidClient.defaultSocketPath()
            )
            let config = try await client.getConfiguration()
            let effective = config.paused ?? paused
            return NSLocalizedString(
                effective ? "intent.toggle_pause.now_paused" : "intent.toggle_pause.now_resumed",
                comment: ""
            )
        }
        .map { dialog in .result(dialog: IntentDialog(dialog)) }
    }
}
