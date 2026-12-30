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
                paused: false,
                sound_default: nil,
                sound_per_kind: nil,
                sound_rate_limit_ms: nil,
                spotlight_indexing: nil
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
                ConfigSectionProvenance(
                    layer: .user,
                    section: "terminals",
                    value: .object(["default": .string("terminal-app")])
                ),
            ],
            system_path: nil,
            user_path: "/Users/dev/.config/ContextBraid/config.toml"
        )
    }

    /// Start loads the describe + the discovery preview + the slice-2
    /// catalogue/preview reads in one pass and the derivation carries them
    /// (the pane catalogue includes the described sections; the repos
    /// preview rides the M66 catalogue).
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
        XCTAssertEqual(
            fake.requests,
            [
                "session.open", "config.describe", "repo.list",
                "platforms.catalogue", "notifications.policies",
            ],
            "start reads every surface the panes render"
        )
        XCTAssertEqual(model.state.sections.map(\.section), ["repos", "privacy", "terminals"])
        XCTAssertEqual(model.state.repos.map(\.name), ["alpha", "beta"], "the preview rides")
        XCTAssertEqual(model.state.userPath, "/Users/dev/.config/ContextBraid/config.toml")

        await model.stop()
        XCTAssertEqual(model.connection, .idle)
        XCTAssertEqual(model.state, .empty, "stopping is honest")
    }

    /// Slice 3 (T4: "Import/export settings; reset."): the export is the
    /// real `config.export` read (the staged document rides back), the
    /// import is the real `config.import` write followed by the read-back
    /// refresh (INV-15), and the reset rides the same coherent seam — the
    /// request sequences pin the order the panes rely on.
    func testExportImportResetRideTheCoherentSeam() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        fake.seed(exportDocument: "schema_version = 2\n\n[privacy]\nauto_download_zip = true\n")
        fake.seed(importChanged: ["auto_download_zip"])
        fake.seed(resetChanged: ["auto_download_zip"])
        let model = SettingsViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")

        let document = await model.exportConfiguration()
        XCTAssertEqual(
            document,
            "schema_version = 2\n\n[privacy]\nauto_download_zip = true\n",
            "the staged document rides back verbatim"
        )

        let imported = await model.importConfiguration(
            "schema_version = 2\n\n[privacy]\nauto_download_zip = false\n"
        )
        XCTAssertTrue(imported, "the import lands")
        XCTAssertTrue(
            fake.requests.contains("config.import"),
            "the write rode the real seam: \(fake.requests)"
        )

        let restored = await model.restoreDefaults(sections: ["privacy"])
        XCTAssertTrue(restored, "the reset lands")
        XCTAssertTrue(
            fake.requests.contains("config.reset"),
            "the restore rode the real seam: \(fake.requests)"
        )
        // Every write re-reads the describe (the read-back INV-15 rides).
        let writes = fake.requests.filter { $0 == "config.import" || $0 == "config.reset" }
        let readBacks = fake.requests.filter { $0 == "config.describe" }
        XCTAssertGreaterThanOrEqual(
            readBacks.count, writes.count,
            "each write is followed by a read-back: \(fake.requests)"
        )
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
            [
                "session.open", "config.describe", "repo.list",
                "platforms.catalogue", "notifications.policies",
                "config.set",
                "config.describe", "repo.list",
                "platforms.catalogue", "notifications.policies",
            ],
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
            [
                "session.open", "config.describe", "repo.list",
                "platforms.catalogue", "notifications.policies",
                "config.set",
                "config.describe", "repo.list",
                "platforms.catalogue", "notifications.policies",
            ]
        )
        XCTAssertEqual(model.state.live?.favorite_editor, "cursor")
    }

    /// T2 slice 2: the per-root depth/ignore editor writes through the new
    /// `config.root_options.set` seam and the read-back re-derives the
    /// Repositories pane from the daemon's describe — never the local flip
    /// (INV-15).
    func testRootOptionsWriteRidesTheReadBack() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        let model = SettingsViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")

        await model.setRootOptions(root: "~/Documents/Repos", depth: 2, ignore: ["target"])
        XCTAssertEqual(
            fake.requests,
            [
                "session.open", "config.describe", "repo.list",
                "platforms.catalogue", "notifications.policies",
                "config.root_options.set",
                "config.describe", "repo.list",
                "platforms.catalogue", "notifications.policies",
            ],
            "the write seam is followed by an honest read-back"
        )
        let repos = model.state.sections.first { $0.section == "repos" }
        let option = repos?.rootOptions?.first { $0.path == "~/Documents/Repos" }
        XCTAssertEqual(option?.depth, 2, "the read-back carries the upserted option")
        XCTAssertEqual(option?.ignore, ["target"])
    }

    /// T2 slice 2: the terminal picker writes through `config.set` (the
    /// M57 seam) and the read-back carries the daemon's answer.
    func testTerminalWriteRidesTheReadBack() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        let model = SettingsViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")

        await model.setTerminal("iterm2")
        XCTAssertEqual(fake.requests.last, "notifications.policies", "the write ends in a read-back")
        let terminals = model.state.sections.first { $0.section == "terminals" }
        XCTAssertEqual(
            terminals?.value.objectValue?["default"], .string("iterm2"),
            "the read-back carries the staged default"
        )
    }

    /// T2 slice 2: the platform catalogue and the policy preview ride the
    /// refresh; an unseeded answer degrades that surface honestly (the
    /// panes render the empty state, INV-15).
    func testCatalogueAndPoliciesRideTheRefresh() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        fake.seed(
            catalogue: PlatformCatalogueResult(
                agents: [AgentCatalogEntry(adapter: nil, id: "aider", label: "Aider", raycast_only: true)],
                browsers: [BrowserCatalogEntry(id: "chrome", installed: false, label: "Chrome")],
                terminals: []
            )
        )
        fake.seed(
            policies: NotificationPoliciesResult(active_focus: nil, paused: true, policies: [])
        )
        let model = SettingsViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.state.catalogue?.agents.first?.id, "aider")
        XCTAssertEqual(model.state.catalogue?.browsers.first?.installed, false)
        XCTAssertEqual(model.state.policies?.paused, true, "the gate rides the preview")
        XCTAssertEqual(model.state.policies?.policies, [], "paused answers the empty set (M91 T4)")
    }

    /// A describe failure keeps the window honestly empty and surfaces the
    /// error — no invented sections (INV-15). The slice-2 catalogue and
    /// preview reads still run: a failed describe degrades that surface,
    /// not the whole pipeline.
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
            [
                "session.open", "config.describe",
                "repo.list", "platforms.catalogue", "notifications.policies",
            ],
            "a failed describe degrades the describe surface; the catalogue reads still run"
        )
    }
}
