// `FocusPresetClientTests.swift` — the M117 client-side pins
// (`docs/milestones/M117.md`): the fake records the Focus Filter intent's
// apply/revert (T3: "Tests for policy switching via intents" — the client
// half), the inbox models decode the daemon shapes with honest defaults,
// and the Focus-map write seam records the settings edit.

import BraidClient
import Foundation
import XCTest

final class FocusPresetClientTests: XCTestCase {
    /// M117 A1 — the client half of the apply/revert contract: the intent
    /// performs `applyFocusMode(mode, active: true)` on engage and
    /// `(mode, active: false)` on `deactivate`; the fake records both and
    /// answers the staged honest outcome.
    func testFakeRecordsTheFocusApplyAndRevert() async throws {
        let fake = BraidClientFake()
        fake.seed(
            focusResult: NotificationsFocusResult(
                active: true, enabled_policies: 0, mode: "work", preset: "deep_work", quiet: true
            )
        )
        let applied = try await fake.applyFocusMode("work", active: true)
        XCTAssertEqual(applied.preset, "deep_work")
        XCTAssertTrue(applied.quiet, "a paused preset answers the quiet set honestly")

        fake.seed(
            focusResult: NotificationsFocusResult(
                active: false, enabled_policies: 1, mode: "work", preset: nil, quiet: false
            )
        )
        let reverted = try await fake.applyFocusMode("work", active: false)
        XCTAssertNil(reverted.preset, "the revert clears the overlay")
        XCTAssertFalse(reverted.active)

        XCTAssertEqual(
            fake.requests,
            ["notifications.focus:work:true", "notifications.focus:work:false"],
            "the intent's apply and deactivate both ride the real verb"
        )
    }

    /// M117 A2 — an unseeded apply throws honestly: the fake never
    /// invents a switch outcome (INV-15).
    func testUnseededFocusApplyThrows() async throws {
        let fake = BraidClientFake()
        do {
            _ = try await fake.applyFocusMode("gaming", active: true)
            XCTFail("an unseeded apply must throw")
        } catch {
            // The honest transport error.
        }
    }

    /// M116 T1 — the `inbox.changed` push decodes the daemon shape; a
    /// partial payload (a pre-M116-style sparse answer) defaults the
    /// missing counts to zero instead of guessing.
    func testInboxChangedDecodeDefaultsMissingCounts() throws {
        let full = try JSONDecoder().decode(
            InboxChangedEvent.self,
            from: Data(#"{"counts": {"new": 2, "seen": 1, "snoozed": 3}}"#.utf8)
        )
        XCTAssertEqual(full.counts.new, 2)
        XCTAssertEqual(full.counts.pending, 3, "the pending total is new + seen")

        let sparse = try JSONDecoder().decode(
            InboxChangedEvent.self, from: Data(#"{"counts": {}}"#.utf8)
        )
        XCTAssertEqual(sparse.counts.pending, 0, "missing counts decode as zero")
    }

    /// M116 T2 — the `inbox.list` snapshot decodes the daemon-shaped
    /// items (the fields the attention surfaces read) and the counts.
    func testInboxListDecodeCarriesItemsAndCounts() throws {
        let payload = """
        {
          "items": [
            {
              "id": "session|web:chrome|default|conv-1|2|needs_attention",
              "session": "web:chrome|default|conv-1",
              "reason": "needs_attention",
              "repo": "demo",
              "browser": "chrome",
              "window_id": 301,
              "tab_id": 402,
              "title": "agent",
              "since_ms": 1797157800000,
              "state": "new",
              "snooze_until_ms": 0,
              "updated_ms": 1797157800000
            }
          ],
          "counts": {"new": 1, "seen": 0, "snoozed": 0}
        }
        """
        let list = try JSONDecoder().decode(InboxListResult.self, from: Data(payload.utf8))
        XCTAssertEqual(list.items.count, 1)
        XCTAssertEqual(list.items[0].id, "session|web:chrome|default|conv-1|2|needs_attention")
        XCTAssertEqual(list.items[0].state, "new")
        XCTAssertEqual(list.items[0].tab_id, 402)
        XCTAssertEqual(list.items[0].session, "web:chrome|default|conv-1")
        XCTAssertEqual(list.counts.pending, 1)
    }

    /// M117 T2 — the Focus-map write records the settings edit and
    /// answers the staged changed keys (the pane re-reads the describe
    /// instead of trusting the flip — INV-15).
    func testSetFocusMapRecordsTheWriteAndAnswersTheChangedKeys() async throws {
        let fake = BraidClientFake()
        fake.seed(focusMapChanged: ["notifications.focus.map"])
        let changed = try await fake.setFocusMap(["work": "deep_work", "sleep": "quiet"])
        XCTAssertEqual(changed, ["notifications.focus.map"])
        XCTAssertEqual(fake.requests, ["config.set:focus_map"])
    }

    /// M116 T1 — a staged push reaches every open `inbox.changed` stream,
    /// the way the menu bar badge refreshes without a poll.
    func testPushReachesTheOpenInboxChangesStream() async throws {
        let fake = BraidClientFake()
        let stream = try await fake.subscribeInboxChanges()
        fake.push(inboxChange: InboxChangedEvent(counts: InboxCounts(new: 2, seen: 0, snoozed: 0)))

        let first = await stream.first(where: { _ in true })
        XCTAssertEqual(first?.counts.new, 2)
    }
}
