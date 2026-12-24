// `WidgetActionDecision.swift` — the widget buttons' decision core
// (`docs/milestones/M118.md` T1: "interactive buttons via App Intents
// (focus, ack, mute)"). The AppIntents `perform()` bodies stay thin:
// resolve the decision here (pure, off-AppIntents, testable on every
// platform — the M92 `MenuBarState` precedent), run the daemon verb,
// localize the copy, report.
//
// INV-15 runs through every decision: the copy is the daemon's honest
// answer (`resolved: false` says so; an unmapped mute window quotes the
// real bound), never a fabricated success.

import BraidWidgets
import Foundation

/// One dialog/label copy decision: the localization catalog key plus the
/// format arguments (the views and the intent dialogs render it through
/// `Localizable.xcstrings` — no hard-coded language, INV-07).
public struct WidgetActionCopy: Equatable, Sendable {
    /// The `Localizable.xcstrings` key.
    public let key: String
    /// The ordered format arguments.
    public let arguments: [String]

    public init(key: String, arguments: [String] = []) {
        self.key = key
        self.arguments = arguments
    }
}

/// The decisions the widget buttons execute.
public enum WidgetActionDecision {
    /// The focus button's target for one repo: the snapshot's stored
    /// route (the fold already applied the M99 rule — "focused tab wins,
    /// then the most recently updated"), else the editor open the M99
    /// resolver falls back to. An unknown repo has no honest target
    /// (`nil`) — the dialog says so.
    public static func focusRoute(
        forRepo repo: String,
        snapshot: WidgetSnapshot
    ) -> WidgetFocusRoute? {
        guard let item = snapshot.items.first(where: { $0.repo == repo }) else {
            return nil
        }
        return item.focusRoute ?? .editor(path: item.repoPath)
    }

    /// The ack button's copy, both honest ways.
    public static func ackCopy(resolved: Bool) -> WidgetActionCopy {
        resolved
            ? WidgetActionCopy(key: "intent.widget_ack.resolved")
            : WidgetActionCopy(key: "intent.widget_ack.stale")
    }

    /// The mute button's copy: the armed window the daemon returned,
    /// quoted in whole minutes.
    public static func muteCopy(untilMs: UInt64, nowMs: UInt64) -> WidgetActionCopy {
        let minutes = untilMs > nowMs ? (untilMs - nowMs) / 60_000 : 0
        return WidgetActionCopy(key: "intent.widget_mute.armed", arguments: ["\(minutes)"])
    }

    /// The pause control's copy: the honest read-back (the M117 intent's
    /// rule — the effective gate, not the requested one).
    public static func pauseCopy(effective: Bool) -> WidgetActionCopy {
        WidgetActionCopy(
            key: effective
                ? "intent.toggle_pause.now_paused"
                : "intent.toggle_pause.now_resumed"
        )
    }

    /// The focus button's copy for the resolved route.
    public static func focusCopy(for route: WidgetFocusRoute) -> WidgetActionCopy {
        switch route {
        case .tab(let browser, _, _):
            WidgetActionCopy(key: "intent.widget_focus.applied", arguments: [browser])
        case .editor:
            WidgetActionCopy(key: "intent.widget_focus.editor")
        }
    }
}
