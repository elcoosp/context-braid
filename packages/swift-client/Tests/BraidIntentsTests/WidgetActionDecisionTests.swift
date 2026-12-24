// `WidgetActionDecisionTests.swift` — the M118 T1 interactive buttons'
// decision core (`docs/milestones/M118.md`: "interactive buttons via App
// Intents (focus, ack, mute)") plus the A2 honesty rule:
//
// > **A2.** Widget actions work with the app closed (daemon running).
//
// The AppIntents `perform()` bodies are thin: resolve the decision, run
// the daemon verb, report the copy. The decisions live here — pure,
// off-AppIntents, testable on every platform (the M92 precedent):
//
// - the focus button walks the snapshot's focus route (the M99
//   resolver's rule) and falls back to the editor open when the repo
//   carries no tab;
// - the ack button reports the daemon's honest `resolved` answer both
//   ways (INV-15);
// - the mute button reports the armed window the daemon returned.

import BraidClient
import BraidWidgets
import Foundation
import XCTest

@testable import BraidIntents

final class WidgetActionDecisionTests: XCTestCase {
    private func snapshot(items: [WidgetSnapshotItem]) -> WidgetSnapshot {
        WidgetSnapshot(
            schemaVersion: WidgetSnapshot.schemaVersion,
            revision: 1,
            generatedAtMs: 1_000,
            paused: false,
            privacyRedacted: false,
            repoCount: items.count,
            workingCount: 0,
            completedCount: 0,
            attentionCount: 0,
            items: items,
            inbox: []
        )
    }

    private func item(
        repo: String, route: WidgetFocusRoute?, path: String = "/repos/x"
    ) -> WidgetSnapshotItem {
        WidgetSnapshotItem(
            id: repo,
            repo: repo,
            repoPath: path,
            branch: "main",
            title: "Working on \(repo)",
            fullTitle: "\(repo): Working on \(repo)",
            state: .working,
            failing: false,
            muted: false,
            focusRoute: route
        )
    }

    /// The focus button uses the snapshot's stored route (the fold
    /// already applied the M99 rule: focused tab wins, then most recent).
    func testFocusUsesTheSnapshotRoute() {
        let route = WidgetFocusRoute(browser: "chrome", windowId: 7, tabId: 2)
        let snapshot = snapshot(items: [item(repo: "alpha", route: route)])
        XCTAssertEqual(
            WidgetActionDecision.focusRoute(forRepo: "alpha", snapshot: snapshot),
            route
        )
    }

    /// No tab on the repo: the honest editor fallback — the same
    /// resolution the `braid://focus/` route takes (openEditor).
    func testFocusWithoutATabFallsBackToTheEditor() {
        let snapshot = snapshot(items: [item(repo: "alpha", route: nil)])
        XCTAssertEqual(
            WidgetActionDecision.focusRoute(forRepo: "alpha", snapshot: snapshot),
            WidgetFocusRoute.editor(path: "/repos/x")
        )
        XCTAssertNil(
            WidgetActionDecision.focusRoute(forRepo: "nope", snapshot: snapshot),
            "an unknown repo has no honest target"
        )
    }

    /// The ack copy is the daemon's answer, both ways (INV-15): resolved
    /// speaks the applied copy, `false` speaks the stale copy.
    func testAckCopyFollowsTheDaemonAnswer() {
        XCTAssertEqual(WidgetActionDecision.ackCopy(resolved: true).key, "intent.widget_ack.resolved")
        XCTAssertEqual(
            WidgetActionDecision.ackCopy(resolved: false).key,
            "intent.widget_ack.stale"
        )
    }

    /// The mute copy carries the armed window the daemon returned — the
    /// dialog quotes the real mute window, not a hardcoded guess.
    func testMuteCopyQuotesTheArmedWindow() {
        let nowMs: UInt64 = 1_000_000
        let copy = WidgetActionDecision.muteCopy(untilMs: nowMs + 90 * 60_000, nowMs: nowMs)
        XCTAssertEqual(copy.key, "intent.widget_mute.armed")
        XCTAssertEqual(copy.arguments, ["90"])
    }

    /// The pause toggle's copy follows the honest read-back (the M117
    /// intent's rule): the effective gate, not the requested one.
    func testPauseCopyFollowsTheEffectiveGate() {
        XCTAssertEqual(
            WidgetActionDecision.pauseCopy(effective: true).key,
            "intent.toggle_pause.now_paused"
        )
        XCTAssertEqual(
            WidgetActionDecision.pauseCopy(effective: false).key,
            "intent.toggle_pause.now_resumed"
        )
    }

    /// A2: with the app closed the intent resolves everything from the
    /// shared snapshot + the daemon — the decision core never consults
    /// app-process state (this test runs in the extension's conditions:
    /// snapshot from the store, decisions pure).
    func testDecisionsRunWithoutAppProcessState() {
        let route = WidgetFocusRoute(browser: "chrome", windowId: 1, tabId: 3)
        let snapshot = snapshot(items: [item(repo: "alpha", route: route)])
        XCTAssertNotNil(
            WidgetActionDecision.focusRoute(forRepo: "alpha", snapshot: snapshot)
        )
        XCTAssertEqual(
            WidgetActionDecision.ackCopy(resolved: false).key,
            "intent.widget_ack.stale"
        )
    }
}
