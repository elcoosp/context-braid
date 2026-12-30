// `WidgetTimelinePolicyTests.swift` — the M118 T2/A1 rules pinned as
// tests (`docs/milestones/M118.md`):
//
// > **T2.** Timeline policy tuned to avoid battery impact; privacy
// > (hide titles when screen locked).
// > **A1.** Widgets update within 15 s of state changes (system
// > permitting) and never exceed budget.
//
// The policy is pure: given the snapshot and a clock it yields the
// entries the provider renders and the reload date it requests. The A1
// budget ("never exceed budget") is the entry cap; the battery rule is
// the 15-minute reload floor; the A1 15-second path is the app-side
// reload that fires on every publish (the store write), outside these
// unit pins — the CI macOS leg exercises the WidgetKit glue.

import BraidClient
import Foundation
import XCTest

@testable import BraidWidgets

final class WidgetTimelinePolicyTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000_000)

    private func snapshot(revision: UInt64 = 1) -> WidgetSnapshot {
        WidgetSnapshot(
            schemaVersion: WidgetSnapshot.schemaVersion,
            revision: revision,
            generatedAtMs: UInt64(now.timeIntervalSince1970 * 1000),
            paused: false,
            privacyRedacted: false,
            repoCount: 2,
            workingCount: 3,
            completedCount: 1,
            attentionCount: 4,
            items: [],
            inbox: []
        )
    }

    /// The entry plan never exceeds the A1 budget — every entry the
    /// provider returns is inside the policy's cap.
    func testEntryPlanNeverExceedsTheBudget() {
        let plan = WidgetTimelinePolicy.batteryAware.plan(
            snapshot: snapshot(), now: now, isRedacted: false
        )
        XCTAssertLessThanOrEqual(
            plan.entries.count, WidgetTimelinePolicy.batteryAware.maxEntries
        )
        XCTAssertFalse(plan.entries.isEmpty)
        for entry in plan.entries {
            XCTAssertEqual(entry.snapshot.revision, 1)
            XCTAssertFalse(entry.isRedacted)
        }
    }

    /// The entries step forward on the policy's grid (the relative
    /// "as of" stamp re-renders every step) and stay inside the horizon —
    /// forward pre-rendering keeps the display honest between reloads
    /// without extra reload requests (the battery rule).
    func testEntriesStepOnTheGridInsideTheHorizon() {
        let policy = WidgetTimelinePolicy.batteryAware
        let plan = policy.plan(snapshot: snapshot(), now: now, isRedacted: false)
        XCTAssertEqual(plan.entries.count, policy.horizonMinutes / policy.stepMinutes)
        for (index, entry) in plan.entries.enumerated() {
            let expected = now.addingTimeInterval(TimeInterval((index + 1) * policy.stepMinutes * 60))
            XCTAssertEqual(
                entry.date.timeIntervalSince1970,
                expected.timeIntervalSince1970,
                accuracy: 0.001
            )
        }
    }

    /// The reload request stays at the battery floor — the widget asks
    /// for its next refresh no earlier than 15 minutes out; the A1
    /// 15-second path is the publisher's reload on write, not this date.
    func testReloadDateHonorsTheBatteryFloor() {
        let policy = WidgetTimelinePolicy.batteryAware
        let plan = policy.plan(snapshot: snapshot(), now: now, isRedacted: false)
        let floor = now.addingTimeInterval(TimeInterval(policy.reloadFloorMinutes * 60))
        XCTAssertGreaterThanOrEqual(plan.reloadAfter, floor)
    }

    /// The redaction flag propagates onto every entry (T2: "hide titles
    /// when screen locked" — the provider builds the locked-screen
    /// timeline from the same policy, redacted).
    func testRedactionPropagatesToEveryEntry() {
        let plan = WidgetTimelinePolicy.batteryAware.plan(
            snapshot: snapshot(), now: now, isRedacted: true
        )
        let policy = WidgetTimelinePolicy.batteryAware
        XCTAssertEqual(plan.entries.count, policy.horizonMinutes / policy.stepMinutes)
        XCTAssertTrue(plan.entries.allSatisfy { $0.isRedacted })
    }

    /// No snapshot yet (the app has not published): the plan is empty
    /// with the same reload floor — the provider renders its placeholder
    /// and the widget still checks back honestly instead of thrashing.
    func testMissingSnapshotYieldsAnEmptyPlanWithTheFloor() {
        let policy = WidgetTimelinePolicy.batteryAware
        let plan = policy.plan(snapshot: nil, now: now, isRedacted: false)
        XCTAssertTrue(plan.entries.isEmpty)
        XCTAssertGreaterThanOrEqual(
            plan.reloadAfter,
            now.addingTimeInterval(TimeInterval(policy.reloadFloorMinutes * 60))
        )
    }

    /// A stale snapshot shortens the plan: past the freshness horizon the
    /// widget renders one honest stale entry and reloads on the floor,
    /// rather than pre-rendering hours of a frozen state (INV-15).
    func testStaleSnapshotCollapsesToASingleEntry() {
        var stale = snapshot()
        stale.generatedAtMs = UInt64(now.timeIntervalSince1970 * 1000)
            &- WidgetSnapshot.staleAfterMs &- 1
        let plan = WidgetTimelinePolicy.batteryAware.plan(
            snapshot: stale, now: now, isRedacted: false
        )
        XCTAssertEqual(plan.entries.count, 1)
        XCTAssertEqual(plan.entries.first?.snapshot.revision, stale.revision)
    }
}

final class WidgetTimelineBenchTests: XCTestCase {
    /// The M118 bench (INV-16 budgets): the publish fold + the timeline
    /// plan stay far under the widget-glance budget even at the glance
    /// cap (20 repos + 8 inbox entries). The `measure` block is the
    /// bench; the assertable gate is the explicit bound after it.
    func testDeriveAndPlanStayUnderTheGlanceBudget() {
        let projects = (0..<20).map { index in
            ProjectWorkspace(
                repo_name: "repo\(index)",
                repo_path: "/repos/repo\(index)",
                tabs: (0..<3).map { tab in
                    TabContextPayload(
                        browser: "chrome", window_id: 7, tab_id: Int64(tab),
                        url: "https://example.agent/chat/\(index)/\(tab)",
                        title: "Working on repo\(index) tab \(tab)",
                        context_snippet: "", status: .working,
                        updated_at_ms: UInt64(1_000 + tab)
                    )
                },
                has_alert: false,
                git_branch: "main"
            )
        }
        let items = (0..<8).map { index in
            InboxItem(
                state: "new", reason: "needs_attention", repo: "repo\(index)",
                id: "id\(index)", session: nil, tab_id: Int64(index),
                since_ms: 1_000
            )
        }
        let payload = DashboardPayload(projects: projects, sessions: nil)
        let inbox = InboxListResult(
            items: items, counts: InboxCounts(new: 8, seen: 0, snoozed: 0)
        )
        let now = Date(timeIntervalSince1970: 1_000_000)
        let nowMs = UInt64(now.timeIntervalSince1970 * 1000)

        measure {
            for revision in 0..<100 {
                let snapshot = WidgetSnapshot.derive(
                    payload: payload, inbox: inbox, paused: false,
                    nowMs: nowMs, revision: UInt64(revision)
                )
                let plan = WidgetTimelinePolicy.batteryAware.plan(
                    snapshot: snapshot, now: now, isRedacted: false
                )
                XCTAssertFalse(plan.entries.isEmpty)
            }
        }
        // The assertable gate: one fold+plan cycle is microseconds-scale
        // (1000 cycles, far under 1 s — the A1 "never exceed budget" at
        // the dashboard cap).
        let start = Date()
        for revision in 0..<1000 {
            let snapshot = WidgetSnapshot.derive(
                payload: payload, inbox: inbox, paused: false,
                nowMs: nowMs, revision: UInt64(revision)
            )
            _ = WidgetTimelinePolicy.batteryAware.plan(
                snapshot: snapshot, now: now, isRedacted: false
            )
        }
        let elapsed = Date().timeIntervalSince(start)
        XCTAssertLessThan(elapsed, 1.0, "1000 fold+plan cycles must stay under 1 s")
    }
}
