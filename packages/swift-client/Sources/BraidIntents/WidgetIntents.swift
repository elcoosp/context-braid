// `WidgetIntents.swift` — the M118 interactive widget actions
// (`docs/milestones/M118.md` T1: "interactive buttons via App Intents
// (focus, ack, mute)") and the M117 intents the widget surfaces embed:
//
// - `BraidWidgetFocusIntent` — jumps to the repo's agent tab (the M99
//   route's rule, resolved from the App Group snapshot) or opens the
//   editor, exactly the resolver's honest fallback;
// - `BraidWidgetAckIntent` — resolves one attention item through the
//   M116 `inbox.ack` verb and writes the confirmed transition back to
//   the snapshot;
// - `BraidWidgetMuteIntent` — arms the M0 8-hour mute window through
//   `repo.mute` and writes the confirmed flag back;
// - `BraidFocusFilter` + `TogglePauseIntent` — MOVED from the app's
//   `FocusFilter.swift` (M117): the widget extension must compile the
//   exact intent types the `ControlWidgetToggleButton` embeds, and a
//   shared package module means one type, one identity, no duplication.
//   This also repairs M117's wiring drift: the file lived on disk but
//   was never a member of the app target's Sources phase, so the app
//   bundle shipped without the intents (see the M118 completion notes).
//
// A2 (`docs/milestones/M118.md`: "Widget actions work with the app
// closed (daemon running)"): every intent performs its daemon verb
// itself over a short-lived session (`BraidIntentSession`) — it never
// delegates to the app process — then refreshes the snapshot cache and
// asks WidgetKit to reload. ADR 0020's "widgets never open the socket"
// governs the TIMELINE reads (snapshot-only); user-initiated actions
// are the documented exception the A2 criterion requires.
//
// Every user-visible string rides `Localizable.xcstrings` (both the app
// and the extension bundle carry the catalog; INV-07).

#if canImport(AppIntents)
import AppIntents
import BraidClient
import BraidWidgets
import Foundation
import WidgetKit

/// AppIntents' `IntentDialog` takes a `LocalizedStringResource`; the
/// computed dialogs here are already-resolved strings, so wrap them
/// through the literal initializer.
private func resolvedDialog(_ text: String) -> IntentDialog {
    IntentDialog(LocalizedStringResource(stringLiteral: text))
}

// MARK: - The Control Center pause toggle (M117 A2 → M118)

/// The stateful Control Center control's toggle (macOS 15
/// `SetValueIntent` for `ControlWidgetToggle`): the boolean value IS the
/// target state, so the control never needs to read the gate to write it
/// (the menu bar's read-back reflects the write, INV-15).
@available(macOS 15.0, *)
public struct BraidPauseToggleIntent: SetValueIntent {
    public static var title: LocalizedStringResource = LocalizedStringResource("intent.toggle_pause.title")
    public static var description: IntentDescription = IntentDescription(
        LocalizedStringResource("intent.toggle_pause.description")
    )

    @Parameter(title: LocalizedStringResource("intent.toggle_pause.paused.title"))
    public var value: Bool

    public init() {}

    public func perform() async throws -> some IntentResult {
        try await BraidIntentSession.withSession { client in
            try await client.setNotificationsPaused(
                value, socketPath: BraidClient.defaultSocketPath()
            )
        }
        return .result()
    }
}

// MARK: - The Control Center pause value

/// The current pause value the `ControlWidgetToggle` renders, read from
/// the daemon's config (INV-15: never a local guess).
@available(macOS 26.0, *)
public struct BraidPauseControlValueProvider: ControlValueProvider {
    public init() {}

    public var previewValue: Bool { false }

    public func currentValue() async throws -> Bool {
        try await BraidIntentSession.withSession { client in
            let config = try await client.getConfiguration()
            return config.paused ?? false
        }
    }
}

// MARK: - Snapshot helpers (the shared cache the intents read/write)

/// The store the intents share. An unsigned/non-macOS build has no App
/// Group container — the intents answer the honest "unavailable" dialog
/// instead of guessing a path (INV-15).
enum WidgetIntentSnapshot {
    /// Reads the published snapshot, `nil` when none exists yet.
    static func read() -> WidgetSnapshot? {
        guard let store = WidgetSnapshotStore.appGroup() else { return nil }
        return (try? store.read()) ?? nil
    }

    /// Writes the mutated snapshot back and reloads the timelines — the
    /// widget's own write path (the app republishes on its next fold).
    static func write(_ snapshot: WidgetSnapshot) {
        guard let store = WidgetSnapshotStore.appGroup() else { return }
        try? store.write(snapshot)
        WidgetCenter.shared.reloadAllTimelines()
    }
}

// MARK: - Focus (T1)

/// The widget's focus button: jumps to the repo's agent tab (the M99
/// rule from the snapshot) or opens the editor — the same resolution
/// the `braid://focus/` route takes.
@available(macOS 14.0, *)
public struct BraidWidgetFocusIntent: AppIntent {
    public static var title: LocalizedStringResource = "intent.widget_focus.title"
    public static var description: IntentDescription = IntentDescription(
        "intent.widget_focus.description"
    )

    /// The repo to focus (the widget button passes the row's repo).
    @Parameter(title: "intent.widget_focus.repo.title")
    public var repo: String

    public init() {}
    public init(repo: String) { self.repo = repo }

    public func perform() async throws -> some IntentResult & ProvidesDialog {
        guard let snapshot = WidgetIntentSnapshot.read() else {
            return .result(dialog: IntentDialog("intent.widget_focus.no_snapshot"))
        }
        guard let route = WidgetActionDecision.focusRoute(forRepo: repo, snapshot: snapshot) else {
            return .result(dialog: resolvedDialog(
                String.localizedStringWithFormat(
                    NSLocalizedString(
                        "intent.widget_focus.unknown_repo", comment: ""
                    ),
                    repo
                )
            ))
        }
        _ = try await BraidIntentSession.withSession { client in
            switch route {
            case .tab(let browser, let windowId, let tabId):
                try await client.focusTab(
                    browser: browser,
                    profileId: nil,
                    windowId: windowId,
                    tabId: tabId
                )
            case .editor(let path):
                try await client.openRepo(path: path, target: .editor)
            }
        }
        let copy = WidgetActionDecision.focusCopy(for: route)
        let format = NSLocalizedString(copy.key, comment: "")
        // The applied copy quotes both the repo and the resolved route's
        // browser; the editor copy quotes the repo (INV-15: the dialog
        // says what actually ran).
        let dialog: String
        if case .tab(let browser, _, _) = route {
            dialog = String.localizedStringWithFormat(format, repo, browser)
        } else {
            dialog = String.localizedStringWithFormat(format, repo)
        }
        return .result(dialog: resolvedDialog(dialog))
    }
}

// MARK: - Ack (T1)

/// The widget's ack button: resolves one attention item through the
/// daemon's `inbox.ack` (M116 T2), then mirrors the confirmed
/// transition into the snapshot. `resolved: false` — an unknown or
/// already-resolved id — reports the stale copy honestly (INV-15).
@available(macOS 14.0, *)
public struct BraidWidgetAckIntent: AppIntent {
    public static var title: LocalizedStringResource = "intent.widget_ack.title"
    public static var description: IntentDescription = IntentDescription(
        "intent.widget_ack.description"
    )

    /// The item's stable id (the delivered alert's dedup id).
    @Parameter(title: "intent.widget_ack.item.title")
    public var itemId: String

    public init() {}
    public init(itemId: String) { self.itemId = itemId }

    public func perform() async throws -> some IntentResult & ProvidesDialog {
        let resolved = try await BraidIntentSession.withSession { client in
            try await client.ackInboxItem(id: itemId)
        }.resolved
        if resolved, let snapshot = WidgetIntentSnapshot.read() {
            WidgetIntentSnapshot.write(snapshot.acknowledging(itemId: itemId))
        }
        let copy = WidgetActionDecision.ackCopy(resolved: resolved)
        return .result(dialog: resolvedDialog(NSLocalizedString(copy.key, comment: "")))
    }
}

// MARK: - Mute (T1)

/// The widget's mute button: arms the M0 8-hour window through
/// `repo.mute`, quotes the daemon's real bound, mirrors the flag.
@available(macOS 14.0, *)
public struct BraidWidgetMuteIntent: AppIntent {
    public static var title: LocalizedStringResource = "intent.widget_mute.title"
    public static var description: IntentDescription = IntentDescription(
        "intent.widget_mute.description"
    )

    /// The repo to mute (the widget button passes the row's repo).
    @Parameter(title: "intent.widget_mute.repo.title")
    public var repo: String

    public init() {}
    public init(repo: String) { self.repo = repo }

    public func perform() async throws -> some IntentResult & ProvidesDialog {
        let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
        let untilMs = try await BraidIntentSession.withSession { client in
            try await client.muteRepo(name: repo, durationMs: 8 * 3_600_000)
        }
        if let snapshot = WidgetIntentSnapshot.read() {
            WidgetIntentSnapshot.write(
                snapshot.muting(repo: repo, untilMs: untilMs, nowMs: nowMs)
            )
        }
        let copy = WidgetActionDecision.muteCopy(untilMs: untilMs, nowMs: nowMs)
        return .result(dialog: resolvedDialog(
            String.localizedStringWithFormat(
                NSLocalizedString(copy.key, comment: ""),
                repo,
                copy.arguments.first ?? "480"
            )
        ))
    }
}

// MARK: - The M117 intents (moved verbatim; see the file header)

/// The M117 Focus Filter: switches the daemon's notification policy set
/// to the preset the settings map assigns to this Focus mode (A1), and
/// reverts to the base set when the Focus exits (A1).
@available(macOS 13.0, *)
struct BraidFocusFilter: SetFocusFilterIntent {
    static var title: LocalizedStringResource = "intent.focus_filter.title"
    static var description: IntentDescription = IntentDescription(
        "intent.focus_filter.description"
    )

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: LocalizedStringResource("ContextBraid Focus"))
    }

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
        let result = try await BraidIntentSession.withSession { client in
            try await client.applyFocusMode(mode, active: true)
        }
        if let preset = result.preset {
            return .result(dialog: resolvedDialog(
                String.localizedStringWithFormat(
                    NSLocalizedString(
                        "intent.focus_filter.applied", comment: ""
                    ),
                    mode, preset
                )
            ))
        }
        // The honest no-op (A2): the mode is not in the settings map.
        return .result(dialog: resolvedDialog(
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
        _ = try? await BraidIntentSession.withSession { client in
            try await client.applyFocusMode(mode, active: false)
        }
    }
}

/// The M117 pause/mute control's AppIntent: flips the daemon's
/// "Pause `ContextBraid`" gate through the documented v1 shim write seam
/// (the same seam the menu bar toggle uses). The Control Center control
/// (`BraidPauseControl`, the widget extension target) embeds it.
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
        let copy = try await BraidIntentSession.withSession { client in
            // The v1 shim write seam (the same line the menu bar toggle
            // sends), then the honest read-back decides the dialog.
            try await client.setNotificationsPaused(
                paused, socketPath: BraidClient.defaultSocketPath()
            )
            let config = try await client.getConfiguration()
            let effective = config.paused ?? paused
            return WidgetActionDecision.pauseCopy(effective: effective)
        }
        return .result(dialog: resolvedDialog(NSLocalizedString(copy.key, comment: "")))
    }
}

#endif
