// `PermissionsViewModelTests.swift` — the M97 live pipeline over the M90
// T4 fake (`docs/milestones/M97.md`). The view model runs on the main
// actor against the scripted client: start issues ONLY the honest read
// (T3's just-in-time policy — no write, no grant request, no prompt at
// launch), the A1 on-return refresh is a plain `refresh()` whose next
// answer reflects the transition (the daemon re-probes per call), and a
// failed read is honestly disconnected.

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class PermissionsViewModelTests: XCTestCase {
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

    /// One describe answer (M97 wire shape; the fake stages it).
    private func describe(
        axState: PermissionState = .granted,
        axStale: Bool = false,
        checkedAtMs: UInt64 = 5_000
    ) -> PermissionsDescribeResult {
        PermissionsDescribeResult(
            checked_at_ms: checkedAtMs,
            permissions: [
                PermissionEntry(
                    deep_link:
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
                    degrades: ["Window focus and cycling cannot target editor windows."],
                    guidance_key: axStale ? "remedy.tcc.stale" : "remedy.tcc.accessibility",
                    kind: .accessibility,
                    stale: axStale,
                    state: axState,
                    why: "Window-title reads map agent tabs to repositories and drive window focus."
                )
            ]
        )
    }

    /// T3 ("Never prompt at launch without context"): start's request
    /// sequence is the session open + the one honest read — no write, no
    /// grant request, nothing prompt-adjacent rides launch.
    func testStartIssuesTheJustInTimeSafeReadOnlySequence() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(permissions: describe())
        let model = PermissionsViewModel(client: fake)

        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        XCTAssertEqual(
            fake.requests,
            ["session.open", "permissions.describe"],
            "T3: launch reads state; it never prompts"
        )
        XCTAssertEqual(model.connection, .live)
        XCTAssertEqual(model.state.rows.map(\.kind), ["accessibility"])
        XCTAssertNil(model.lastError)
    }

    /// A1 ("Each permission state transition is reflected within 2 s of
    /// the user returning to the app"): the on-return refresh re-reads the
    /// describe and the next answer carries the transition — the daemon
    /// re-probes per call, so no cached state is ever served.
    func testRefreshOnReturnReflectsTheTransition() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(permissions: describe())
        let model = PermissionsViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")
        XCTAssertEqual(model.state.rows[0].statusTitle, "Granted")

        // The user revoked in System Settings and returned to the app.
        fake.seed(permissions: describe(axState: .denied, checkedAtMs: 6_500))
        await model.refresh()

        XCTAssertEqual(model.state.rows[0].statusTitle, "Denied")
        XCTAssertEqual(model.state.checkedAtMs, 6_500, "the fresh probe run is stamped")
        XCTAssertEqual(
            fake.requests,
            ["session.open", "permissions.describe", "permissions.describe"],
            "the on-return hook is one more honest read"
        )
    }

    /// INV-15: a describe the daemon could not answer leaves the window
    /// honestly failed — the empty state plus the error, never a stale
    /// copy or a local guess.
    func testUnseededDescribeIsHonestlyFailed() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        let model = PermissionsViewModel(client: fake)

        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        XCTAssertEqual(model.connection, .failed(model.lastError ?? ""))
        XCTAssertEqual(model.state, .empty)
        XCTAssertNotNil(model.lastError)
    }
}
