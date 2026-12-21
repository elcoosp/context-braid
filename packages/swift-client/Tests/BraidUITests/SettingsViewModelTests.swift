// `SettingsViewModelTests.swift` — the M96 live pipeline over the M90 T4
// fake (`docs/milestones/M96.md`). The view model runs on the main actor
// against the scripted client: the reads ride start and explicit refresh
// (no timers), the Privacy toggle rides the real `config.set` seam and
// re-reads the daemon's describe (INV-15), and a failed session is
// honestly disconnected. The wire behavior of the describe is pinned
// separately in `BraidClientTests` and the daemon's
// `config_describe.rs` integration test.

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class SettingsViewModelTests: XCTestCase {
    /// The capabilities answer the fake stages (M23 handshake, ok verdict).
    private func capabilities() -> SessionCapabilities {
        SessionCapabilities(
            compatibility: nil,
            daemon_version: "0.5.0-beta.1",
            events: ["dashboard.updated"],
            features: [],
            heartbeat_ms: 15_000,
            max_frame: 4_194_304,
            protocol: "v2",
            server_time_ms: 1
        )
    }

    /// The layered describe the fake stages (M96 T1 shape).
    private func describe(liveAutoDownload: Bool = false) -> ConfigDescribeResult {
        ConfigDescribeResult(
            live: ConfigGetResult(
                auto_download_zip: liveAutoDownload,
                editors: [],
                favorite_editor: "zed",
                min_working_ms: 2_000,
                notify_when_focused: true,
                paused: false
            ),
            problems: [],
            schema_version: 2,
            sections: [
                ConfigSectionProvenance(
                    layer: .user,
                    section: "repos",
                    value: .object([
                        "roots": .array([.string("~/Documents/Repos")]),
                    ])
                ),
                ConfigSectionProvenance(
                    layer: .default,
                    section: "privacy",
                    value: .object(["auto_download_zip": .bool(liveAutoDownload)])
                ),
            ],
            system_path: nil,
            user_path: "/Users/dev/.config/ContextBraid/config.toml"
        )
    }

    /// Start loads the describe + the discovery preview in one pass and
    /// the derivation carries them (the pane catalogue includes the
    /// described sections; the repos preview rides the M66 catalogue).
    func testStartLoadsTheDescribeAndRepoPreview() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        fake.seed(repos: [
            RepoEntry(name: "alpha", path: "/repos/alpha", pinned: true),
            RepoEntry(name: "beta", path: "/repos/beta", pinned: false),
        ])
        let model = SettingsViewModel(client: fake)
        XCTAssertEqual(model.state, .empty, "before start it is honest")
        XCTAssertEqual(model.connection, .idle)

        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.connection, .live)
        XCTAssertEqual(fake.requests, ["session.open", "config.describe", "repo.list"])
        XCTAssertEqual(model.state.sections.map(\.section), ["repos", "privacy"])
        XCTAssertEqual(model.state.repos.map(\.name), ["alpha", "beta"], "the preview rides")
        XCTAssertEqual(model.state.userPath, "/Users/dev/.config/ContextBraid/config.toml")

        await model.stop()
        XCTAssertEqual(model.connection, .idle)
        XCTAssertEqual(model.state, .empty, "stopping is honest")
    }

    /// T2: the Privacy toggle writes through `config.set` and then
    /// re-reads the describe — the pane shows the daemon's answer, never
    /// the local flip (INV-15).
    func testPrivacyToggleWritesAndReadsBack() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe(liveAutoDownload: false))
        let model = SettingsViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.state.live?.auto_download_zip, false)

        await model.setAutoDownloadZip(true)
        XCTAssertEqual(
            fake.requests,
            ["session.open", "config.describe", "repo.list", "config.set", "config.describe", "repo.list"],
            "the write is followed by an honest read-back"
        )
        XCTAssertEqual(model.state.live?.auto_download_zip, true, "the read-back carries the flip")
    }

    /// T1: the favorite-editor picker writes through `config.set` and the
    /// read-back carries the daemon's answer.
    func testFavoriteEditorWriteRidesTheReadBack() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        let model = SettingsViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.state.live?.favorite_editor, "zed")

        await model.setFavoriteEditor("cursor")
        XCTAssertEqual(
            fake.requests,
            ["session.open", "config.describe", "repo.list", "config.set", "config.describe", "repo.list"]
        )
        XCTAssertEqual(model.state.live?.favorite_editor, "cursor")
    }

    /// A describe failure keeps the window honestly empty and surfaces the
    /// error — no invented sections (INV-15).
    func testDescribeFailureSurfacesHonestly() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        // No describe staged: the fake throws the transport error.
        let model = SettingsViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.connection, .live, "the session opened; only the read failed")
        XCTAssertEqual(model.state, .empty)
        XCTAssertNotNil(model.lastError)
        XCTAssertEqual(
            fake.requests,
            ["session.open", "config.describe"],
            "a failed describe skips the dependent reads"
        )
    }
}
