// `WidgetSnapshotTests.swift` — the M118 acceptance criteria pinned as
// tests (`docs/milestones/M118.md`). Each test quotes the criterion or
// plan line it verifies:
//
// > **T1.** WidgetKit extension (small/medium/large) reading from a
// > shared App Group snapshot written by the app; interactive buttons
// > via App Intents (focus, ack, mute).
//
// The snapshot is the shared App Group payload, so its fold has to be
// the honest projection of the dashboard + inbox the app already holds
// (the `MenuBarState.derive` conventions: INV-05 truncation, INV-15
// honesty), and its mutations must mirror only what the daemon
// confirmed. Everything here runs off-WidgetKit with an injected clock
// (M24's fake rule).

import BraidClient
import Foundation
import XCTest

@testable import BraidWidgets

/// Builds one project with `count` tabs of the given status; `alert`
/// flips the first tab to `needsAttention` (the menu-bar fixture
/// convention, M92). `focused` marks the last tab `is_focused` so the
/// focus-route selection is observable.
private func project(
    _ name: String,
    tabs count: Int,
    status: AgentStatus,
    branch: String? = nil,
    focused: Bool = false,
    mutedUntilMs: UInt64? = nil,
    branchCi: BranchCiPayload? = nil
) -> ProjectWorkspace {
    var payload = ProjectWorkspace(
        repo_name: name,
        repo_path: "/repos/\(name)",
        tabs: (0..<count).map { index in
            var tab = TabContextPayload(
                browser: "chrome",
                window_id: 7,
                tab_id: Int64(index),
                url: "https://example.agent/chat/\(name)/\(index)",
                title: "Working on \(name) tab \(index)",
                context_snippet: "",
                status: status,
                updated_at_ms: UInt64(1_000 + index)
            )
            if focused && index == count - 1 {
                tab.is_focused = true
            }
            return tab
        },
        has_alert: status == .needsAttention,
        git_branch: branch,
        muted_until_ms: mutedUntilMs,
        branch_ci: branchCi
    )
    return payload
}

private func tab(_ name: String, index: Int, status: AgentStatus) -> TabContextPayload {
    TabContextPayload(
        browser: "chrome",
        window_id: 7,
        tab_id: Int64(index),
        url: "https://example.agent/chat/\(name)/\(index)",
        title: "Working on \(name) tab \(index)",
        context_snippet: "",
        status: status,
        updated_at_ms: UInt64(1_000 + index)
    )
}

private func inboxList(items: [InboxItem], new: UInt64, seen: UInt64) -> InboxListResult {
    InboxListResult(items: items, counts: InboxCounts(new: new, seen: seen, snoozed: 0))
}

final class WidgetSnapshotTests: XCTestCase {
    private let nowMs: UInt64 = 1_000_000

    /// The fold counts what the dashboard honestly carries (INV-15): the
    /// per-status tab counts and the repo total ride straight through.
    func testDeriveCountsTheDashboard() {
        let payload = DashboardPayload(
            projects: [
                project("alpha", tabs: 2, status: .working),
                project("beta", tabs: 1, status: .completed),
                project("gamma", tabs: 3, status: .idle),
            ],
            sessions: nil
        )
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 0, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        XCTAssertEqual(snapshot.repoCount, 3)
        XCTAssertEqual(snapshot.workingCount, 2)
        XCTAssertEqual(snapshot.completedCount, 1)
        XCTAssertEqual(snapshot.paused, false)
        XCTAssertEqual(snapshot.revision, 1)
        XCTAssertEqual(snapshot.generatedAtMs, nowMs)
        XCTAssertEqual(snapshot.schemaVersion, WidgetSnapshot.schemaVersion)
    }

    /// The attention count is the M116 inbox pending total (`new + seen`,
    /// the same number the M117 badge shows) — never a local re-derivation
    /// from tab statuses that could disagree with the daemon's queue.
    func testAttentionCountIsTheInboxPendingTotal() {
        let payload = DashboardPayload(
            projects: [project("alpha", tabs: 1, status: .needsAttention)],
            sessions: nil
        )
        let item = InboxItem(
            state: "new", reason: "needs_attention", repo: "alpha", id: "a1",
            session: nil, tab_id: 0, since_ms: nowMs
        )
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [item], new: 3, seen: 2),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        XCTAssertEqual(snapshot.attentionCount, 5)
    }

    /// INV-05: row titles are truncated (≤ 38 chars) with the full text
    /// kept — the same rule the menu bar rows obey.
    func testTitlesRespectTheTruncationBudget() throws {
        let longTitle = String(repeating: "x", count: 60)
        var payload = DashboardPayload(
            projects: [project("alpha", tabs: 0, status: .idle)],
            sessions: nil
        )
        payload.projects[0].tabs = [
            TabContextPayload(
                browser: "chrome", window_id: 7, tab_id: 0,
                url: "https://example.agent", title: longTitle,
                context_snippet: "", status: .working, updated_at_ms: 1_000
            )
        ]
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 0, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        let item = try XCTUnwrap(snapshot.items.first)
        XCTAssertLessThanOrEqual(item.title.count, 38)
        XCTAssertEqual(item.fullTitle, "alpha: \(longTitle)")
    }

    /// The focus route mirrors the M99 resolver's honest choice — the
    /// focused tab wins, then the most recently updated (URLActions.swift:
    /// "the same honest 'the tab the agent is working in'") — and carries
    /// the tab address the `tab.focus` verb addresses.
    func testFocusRoutePrefersTheFocusedTabThenTheMostRecent() {
        var payload = DashboardPayload(
            projects: [project("alpha", tabs: 0, status: .working)],
            sessions: nil
        )
        payload.projects[0].tabs = [
            tab("alpha", index: 1, status: .working),
            tab("alpha", index: 2, status: .working),
        ]
        payload.projects[0].tabs[1].is_focused = true
        var snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 0, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        XCTAssertEqual(
            snapshot.items.first?.focusRoute,
            WidgetFocusRoute(browser: "chrome", windowId: 7, tabId: 2)
        )

        // No focused tab: the most recently updated wins (index 2's stamp).
        payload.projects[0].tabs[1].is_focused = false
        payload.projects[0].tabs[1].updated_at_ms = 2_500
        snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 0, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        XCTAssertEqual(
            snapshot.items.first?.focusRoute,
            WidgetFocusRoute(browser: "chrome", windowId: 7, tabId: 2)
        )
    }

    /// The mute and CI-failure flags mirror the M92 workspace semantics:
    /// a live mute window flags the row, a failed `branch_ci` flags it —
    /// never folded into the state token (INV-15: the glyph and the flag
    /// are different facts).
    func testMuteAndCiFailureFlagsMirrorTheMenuBarSemantics() {
        let payload = DashboardPayload(
            projects: [
                project(
                    "muted",
                    tabs: 1,
                    status: .working,
                    mutedUntilMs: nowMs + 60_000
                ),
                project(
                    "broken", tabs: 1, status: .working,
                    branchCi: BranchCiPayload(branch: "main", state: "failure")
                ),
            ],
            sessions: nil
        )
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 0, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        XCTAssertEqual(snapshot.items.first { $0.repo == "muted" }?.muted, true)
        XCTAssertEqual(snapshot.items.first { $0.repo == "broken" }?.failing, true)
        XCTAssertEqual(snapshot.items.first { $0.repo == "broken" }?.state, .working)
    }

    /// The glanceable list stays bounded (the widget families render at
    /// most the cap): items beyond the cap are dropped, the repo count
    /// stays honest.
    func testItemListStaysWithinTheCap() {
        let payload = DashboardPayload(
            projects: (0..<20).map { project("repo\($0)", tabs: 1, status: .working) },
            sessions: nil
        )
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 0, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        XCTAssertEqual(snapshot.items.count, WidgetSnapshot.itemCountLimit)
        XCTAssertEqual(snapshot.repoCount, 20)
    }

    /// The inbox mirror carries only the pending (new/seen) items in the
    /// daemon's order, capped for the large family.
    func testInboxMirrorCarriesPendingItemsInOrder() {
        let items = (0..<12).map { index in
            InboxItem(
                state: index % 3 == 0 ? "seen" : "new", reason: "needs_attention",
                repo: "repo\(index)", id: "id\(index)", session: nil,
                tab_id: Int64(index), since_ms: nowMs - UInt64(index)
            )
        }
        let payload = DashboardPayload(projects: [], sessions: nil)
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: items, new: 8, seen: 4),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        XCTAssertEqual(snapshot.inbox.count, WidgetSnapshot.inboxItemLimit)
        XCTAssertEqual(snapshot.inbox.first?.id, "id0")
        XCTAssertTrue(snapshot.inbox.allSatisfy { $0.state == "new" || $0.state == "seen" })
    }

    /// T2 privacy: the redacted snapshot keeps every count and flag but
    /// blanks the display strings ("hide titles when screen locked") —
    /// the view renders numbers and glyphs only.
    func testRedactionBlanksTitlesAndKeepsCounts() {
        let payload = DashboardPayload(
            projects: [project("alpha", tabs: 1, status: .working, branch: "feat/x")],
            sessions: nil
        )
        let item = InboxItem(
            state: "new", reason: "needs_attention", repo: "alpha", id: "a1",
            session: nil, tab_id: 0, since_ms: nowMs
        )
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [item], new: 1, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        let redacted = snapshot.redactedForPrivacy
        XCTAssertTrue(redacted.privacyRedacted)
        XCTAssertEqual(redacted.attentionCount, snapshot.attentionCount)
        XCTAssertEqual(redacted.workingCount, snapshot.workingCount)
        for row in redacted.items {
            XCTAssertTrue(row.title.isEmpty)
            XCTAssertTrue(row.fullTitle.isEmpty)
            XCTAssertNil(row.branch)
        }
        for entry in redacted.inbox {
            XCTAssertTrue(entry.repo.isEmpty)
        }
        XCTAssertEqual(redacted.items.first?.state, .working)
    }

    /// T1's ack button: acknowledging a pending entry removes it from the
    /// mirror and decrements the count — the mutation only ever mirrors
    /// the daemon's confirmed `inbox.ack` (`resolved: true`), never a
    /// guess (INV-15).
    func testAcknowledgingRemovesAPendingEntry() {
        let item = InboxItem(
            state: "new", reason: "needs_attention", repo: "alpha", id: "a1",
            session: nil, tab_id: 0, since_ms: nowMs
        )
        let payload = DashboardPayload(projects: [], sessions: nil)
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [item], new: 1, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        let acked = snapshot.acknowledging(itemId: "a1")
        XCTAssertTrue(acked.inbox.isEmpty)
        XCTAssertEqual(acked.attentionCount, 0)
        XCTAssertEqual(
            acked.revision, snapshot.revision,
            "the writer bumps the revision, not the mutation"
        )

        // An unknown id changes nothing (the honest no-op).
        let untouched = snapshot.acknowledging(itemId: "nope")
        XCTAssertEqual(untouched, snapshot)
    }

    /// T1's mute button: the confirmed `repo.mute` arms the row's mute
    /// flag until the daemon's answer says so — counts stay untouched.
    func testMutingArmsTheRowUntilTheDaemonAnswer() {
        let payload = DashboardPayload(
            projects: [project("alpha", tabs: 1, status: .working)],
            sessions: nil
        )
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 0, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        let muted = snapshot.muting(
            repo: "alpha", untilMs: nowMs + 8 * 3_600_000, nowMs: nowMs
        )
        XCTAssertEqual(muted.items.first?.muted, true)
        XCTAssertEqual(muted.attentionCount, snapshot.attentionCount)

        // A repo the snapshot does not carry is the honest no-op.
        XCTAssertEqual(
            snapshot.muting(repo: "nope", untilMs: nowMs + 1, nowMs: nowMs),
            snapshot
        )
    }

    /// A stale snapshot says so (INV-15 honesty): past the freshness
    /// horizon the widget renders the stale state instead of pretending
    /// the numbers are live.
    func testStalenessBeyondTheHorizonIsDetectable() {
        let payload = DashboardPayload(projects: [], sessions: nil)
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 0, seen: 0),
            paused: false,
            nowMs: nowMs,
            revision: 1
        )
        XCTAssertFalse(snapshot.isStale(nowMs: nowMs + 60_000))
        XCTAssertTrue(snapshot.isStale(nowMs: nowMs + WidgetSnapshot.staleAfterMs + 1))
    }

    /// The snapshot crosses the App Group boundary as JSON: the round
    /// trip preserves the fold exactly (the store test exercises the
    /// file; this pins the codable shape itself).
    func testJsonRoundTripPreservesTheFold() throws {
        let payload = DashboardPayload(
            projects: [project("alpha", tabs: 1, status: .working, branch: "main")],
            sessions: nil
        )
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inboxList(items: [], new: 2, seen: 1),
            paused: true,
            nowMs: nowMs,
            revision: 7
        )
        let data = try JSONEncoder().encode(snapshot)
        let decoded = try JSONDecoder().decode(WidgetSnapshot.self, from: data)
        XCTAssertEqual(decoded, snapshot)
    }
}
