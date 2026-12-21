// `SettingsStateTests.swift` — the M96 T1 pure derivation
// (`docs/milestones/M96.md`). The settings window renders the daemon's
// layered describe verbatim: sections keep the daemon's stable order,
// the layer names render raw, validation problems ride through, and the
// empty state is honest (nothing described — nothing shown).

import BraidClient
import XCTest

@testable import BraidUI

final class SettingsStateTests: XCTestCase {
    /// A describe answer mirroring the daemon's: the repos section at the
    /// user layer, privacy at the default layer, one validation problem.
    private func describe(
        liveAutoDownload: Bool = false,
        userPath: String? = "/Users/dev/.config/ContextBraid/config.toml"
    ) -> ConfigDescribeResult {
        ConfigDescribeResult(
            live: ConfigGetResult(
                auto_download_zip: liveAutoDownload,
                editors: [],
                favorite_editor: "zed",
                min_working_ms: 2_000,
                notify_when_focused: true,
                paused: false
            ),
            problems: ["unknown key `notifcations` (line 12)"],
            schema_version: 2,
            sections: [
                ConfigSectionProvenance(
                    layer: .default,
                    section: "privacy",
                    value: .object(["auto_download_zip": .bool(false)])
                ),
                ConfigSectionProvenance(
                    layer: .user,
                    section: "repos",
                    value: .object([
                        "ignore": .array([.string(".git"), .string("node_modules")]),
                        "pinned": .array([.string("/repos/alpha")]),
                        "roots": .array([.string("~/Documents/Repos")]),
                    ])
                ),
            ],
            system_path: nil,
            user_path: userPath
        )
    }

    /// The derivation carries the daemon's answer verbatim (INV-15): the
    /// stable section order, the raw layer names, the exact problems and
    /// the live values the editable controls bind to.
    func testDeriveCarriesTheDescribeVerbatim() {
        let state = SettingsStateDerivation.derive(
            pane: .general,
            describe: describe(),
            repos: []
        )
        XCTAssertEqual(state.sections.map(\.section), ["privacy", "repos"], "daemon order")
        XCTAssertEqual(state.sections.map(\.layer), ["default", "user"], "raw layer names")
        XCTAssertEqual(state.problems, ["unknown key `notifcations` (line 12)"])
        XCTAssertEqual(state.live?.favorite_editor, "zed")
        XCTAssertEqual(state.live?.paused, false)
        XCTAssertEqual(state.userPath, "/Users/dev/.config/ContextBraid/config.toml")
    }

    /// The Repositories pane's lists decode leniently from the section
    /// value (T2's roots/pinned/ignore rows); a foreign shape keeps the
    /// row empty instead of lying.
    func testRepoSectionDecodesLeniently() {
        let state = SettingsStateDerivation.derive(
            pane: .repositories,
            describe: describe(),
            repos: []
        )
        let repos = state.sections.first { $0.section == "repos" }
        XCTAssertEqual(repos?.repoRoots, ["~/Documents/Repos"])
        XCTAssertEqual(repos?.pinnedRepos, ["/repos/alpha"])
        XCTAssertEqual(repos?.ignoreGlobs, [".git", "node_modules"])
        let privacy = state.sections.first { $0.section == "privacy" }
        XCTAssertNil(privacy?.repoRoots, "a foreign section decodes to nothing, not a guess")
    }

    /// Without a describe the window shows the honest empty state.
    func testMissingDescribeIsTheEmptyState() {
        let state = SettingsStateDerivation.derive(pane: .advanced, describe: nil, repos: [])
        XCTAssertEqual(state, .empty)
        XCTAssertEqual(state.sections.count, 0)
        XCTAssertNil(state.live)
    }

    /// The pane catalogue ships exactly the seams the first slice owns —
    /// a new pane is a deliberate M96 slice, not an accident.
    func testPaneCatalogueIsTheSliceMap() {
        XCTAssertEqual(SettingsPane.allCases.map(\.rawValue), [
            "general", "repositories", "privacy", "advanced",
        ])
    }
}
