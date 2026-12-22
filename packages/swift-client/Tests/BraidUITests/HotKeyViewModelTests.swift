// `HotKeyViewModelTests.swift` — the M98 live pipeline over the M90 T4
// fake (`docs/milestones/M98.md`). The view model runs on the main actor
// against the scripted client: start issues only the honest read, the A2
// gate refuses conflicted/invalid candidates LOCALLY (nothing is sent),
// an accepted write rides `shortcuts.set` and is followed by the fresh
// describe read-back (INV-15), and a removal reads back `nil`.

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class HotKeyViewModelTests: XCTestCase {
    /// The capabilities answer the fake stages (M23 handshake, ok verdict).
    private func capabilities() -> SessionCapabilities {
        SessionCapabilities(
            compatibility: nil,
            daemon_version: "0.5.0-beta.1",
            events: [],
            features: [],
            heartbeat_ms: 15_000,
            max_frame: 4_194_304,
            protocol: "v2",
            server_time_ms: 1
        )
    }

    /// One describe answer (M98 wire shape; the fake stages it) — the six
    /// action rows from the daemon's catalogue with the bindings the
    /// caller asks for.
    private func describe(_ bindings: [ShortcutsBinding]) -> ShortcutsDescribeResult {
        ShortcutsDescribeResult(
            actions: ["open_cockpit", "open_palette", "cycle_project", "jump_alert", "toggle_mute", "pause"]
                .map { id in
                    ShortcutsActionEntry(
                        help: "What \(id) does.",
                        id: id,
                        label_key: "shortcuts.action.\(id)",
                        raycast_hint: "Raycast instruction for \(id)."
                    )
                },
            bindings: bindings,
            problems: []
        )
    }

    /// Start's request sequence is the session open + the one honest read
    /// — the pane renders the daemon's answer, never a local guess.
    func testStartIssuesTheReadOnlySequence() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(shortcuts: describe([]))
        let model = HotKeyViewModel(client: fake)

        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        XCTAssertEqual(
            fake.requests,
            ["session.open", "shortcuts.describe"],
            "start reads state; it never writes"
        )
        XCTAssertEqual(model.connection, .live)
        XCTAssertEqual(model.state.rows.count, 6, "the catalogue rides the answer")
        XCTAssertNil(model.lastError)
    }

    /// A2 ("Conflicts are flagged before saving"): a conflicted candidate
    /// is refused LOCALLY — no write is sent, the verdict rides the state
    /// and the describe state is untouched.
    func testConflictedSaveIsRefusedBeforeTheWire() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(shortcuts: describe([
            ShortcutsBinding(accelerator: "Alt+Cmd+C", action: "open_cockpit")
        ]))
        fake.seed(shortcutBinding: "Alt+Cmd+C", for: "pause")
        let model = HotKeyViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        await model.save(action: "pause", accelerator: "Cmd+Alt+C")

        XCTAssertFalse(
            fake.requests.contains("shortcuts.set"),
            "A2: the conflicted write never reaches the wire: \(fake.requests)"
        )
        if case .duplicate = model.pendingConflict {
            // flagged
        } else {
            XCTFail("the duplicate verdict rides the state")
        }
        XCTAssertNotNil(model.lastError)
    }

    /// A2: an invalid candidate (bare key) is refused locally too — the
    /// grammar hint is the verdict, nothing is sent.
    func testInvalidSaveIsRefusedBeforeTheWire() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(shortcuts: describe([]))
        let model = HotKeyViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        await model.save(action: "pause", accelerator: "bare")

        XCTAssertFalse(
            fake.requests.contains("shortcuts.set"),
            "an invalid combo never reaches the wire"
        )
        if case .invalid = model.pendingConflict {
            // flagged
        } else {
            XCTFail("the invalid verdict rides the state")
        }
    }

    /// An accepted write rides `shortcuts.set` and is followed by the
    /// fresh describe read-back (INV-15) — the pane renders what the
    /// daemon now holds, never a local flip.
    func testAcceptedSaveRidesTheWriteAndReadsBack() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(shortcuts: describe([]))
        let model = HotKeyViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        // The write lands, then the pane's own re-read answers the new
        // state (the fake stages the describe fresh per call).
        fake.seed(shortcuts: describe([
            ShortcutsBinding(accelerator: "Alt+Cmd+P", action: "pause")
        ]))
        fake.seed(shortcutBinding: "Alt+Cmd+P", for: "pause")
        await model.save(action: "pause", accelerator: "Cmd+Alt+P")

        XCTAssertEqual(
            fake.requests,
            ["session.open", "shortcuts.describe", "shortcuts.set:pause", "shortcuts.describe"],
            "the write is followed by the read-back (INV-15)"
        )
        XCTAssertEqual(
            model.state.rows.first(where: { $0.id == "pause" })?.binding,
            "Alt+Cmd+P",
            "the read-back binding is what the pane renders"
        )
        XCTAssertNil(model.pendingConflict)
    }

    /// A removal (`accelerator: nil`) skips the conflict gate (nothing to
    /// conflict), rides the write and reads back the unbound state.
    func testRemovalRidesTheWriteAndReadsBackNil() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(shortcuts: describe([
            ShortcutsBinding(accelerator: "Alt+Cmd+P", action: "pause")
        ]))
        let model = HotKeyViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        fake.seed(shortcuts: describe([]))
        fake.seed(shortcutBinding: nil, for: "pause")
        await model.save(action: "pause", accelerator: nil)

        XCTAssertEqual(
            fake.requests,
            ["session.open", "shortcuts.describe", "shortcuts.set:pause", "shortcuts.describe"]
        )
        XCTAssertNil(
            model.state.rows.first(where: { $0.id == "pause" })?.binding,
            "the removal reads back unbound — the per-action off"
        )
        XCTAssertFalse(model.state.rows.first(where: { $0.id == "pause" })!.enabled)
    }
}
