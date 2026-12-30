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
    /// user layer (with a per-root option), privacy at the default layer,
    /// one validation problem.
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
                paused: false,
                sound_default: nil,
                sound_per_kind: nil,
                sound_rate_limit_ms: nil,
                spotlight_indexing: nil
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
                        "root_options": .array([
                            .object([
                                "depth": .int(2),
                                "ignore": .array([.string("target")]),
                                "path": .string("~/Documents/Repos"),
                            ]),
                            .object([
                                "path": .string("~/Documents/More"),
                            ]),
                        ]),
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

    /// The per-root options decode leniently (M96 T2 slice 2: the
    /// Repositories pane's depth/ignore rows); a missing depth is the
    /// honest unbounded default, a foreign section decodes to nothing.
    func testRootOptionsDecodeLeniently() {
        let state = SettingsStateDerivation.derive(
            pane: .repositories,
            describe: describe(),
            repos: []
        )
        let repos = state.sections.first { $0.section == "repos" }
        let options = repos?.rootOptions
        XCTAssertEqual(options?.count, 2, "both root options ride the describe")
        XCTAssertEqual(options?.first?.path, "~/Documents/Repos")
        XCTAssertEqual(options?.first?.depth, 2)
        XCTAssertEqual(options?.first?.ignore, ["target"])
        XCTAssertEqual(options?.first?.depthLabel, "2")
        XCTAssertEqual(options?.last?.depth, nil, "no depth is the unbounded M66 default")
        XCTAssertEqual(options?.last?.depthLabel, "unbounded")
        XCTAssertEqual(options?.last?.ignore, [])
        let privacy = state.sections.first { $0.section == "privacy" }
        XCTAssertNil(privacy?.rootOptions, "a foreign section decodes to nothing, not a guess")
    }

    /// The M35 catalogue and the M110 preview ride the state verbatim
    /// (M96 T2 slice 2); absent answers stay `nil` — the panes render the
    /// honest empty state instead of a guess.
    func testCatalogueAndPoliciesRideTheState() {
        let catalogue = PlatformCatalogueResult(
            agents: [
                AgentCatalogEntry(
                    adapter: "zai", id: "zai", label: "Z.ai", raycast_only: false
                ),
                AgentCatalogEntry(
                    adapter: nil, id: "aider", label: "Aider", raycast_only: true
                ),
            ],
            browsers: [
                BrowserCatalogEntry(id: "chrome", installed: false, label: "Chrome")
            ],
            terminals: [
                TerminalCatalogEntry(
                    focus_driver: "applescript-tty",
                    id: "terminal-app",
                    installed: true,
                    kind: "emulator",
                    label: "Terminal"
                )
            ]
        )
        let policies = NotificationPoliciesResult(
            active_focus: nil,
            paused: false,
            policies: [
                PolicyPreviewEntry(
                    actions: ["banner", "sound"],
                    digest: false,
                    enabled: true,
                    escalates: false,
                    focused_hold: true,
                    id: "legacy-global",
                    kinds: [],
                    rate_limited: false,
                    scope: "global"
                )
            ]
        )
        let state = SettingsStateDerivation.derive(
            pane: .notifications,
            describe: describe(),
            repos: [],
            catalogue: catalogue,
            policies: policies
        )
        XCTAssertEqual(state.catalogue?.agents.count, 2)
        XCTAssertEqual(state.catalogue?.agents.first?.adapter, "zai", "the adapter id rides when present")
        XCTAssertNotNil(state.catalogue?.agents.last?.raycast_only)
        XCTAssertEqual(state.catalogue?.browsers.first?.installed, false)
        XCTAssertEqual(state.catalogue?.terminals.first?.focus_driver, "applescript-tty")
        XCTAssertEqual(state.policies?.policies.count, 1)
        XCTAssertEqual(state.policies?.policies.first?.id, "legacy-global")
        XCTAssertEqual(state.policies?.policies.first?.scope, "global")
        XCTAssertEqual(state.policies?.policies.first?.actions, ["banner", "sound"])
        XCTAssertEqual(state.policies?.policies.first?.focused_hold, true)
        let absent = SettingsStateDerivation.derive(
            pane: .browsers,
            describe: describe(),
            repos: []
        )
        XCTAssertNil(absent.catalogue, "no answer — no catalogue (INV-15)")
        XCTAssertNil(absent.policies, "no answer — no preview (INV-15)")
    }

    /// Without a describe the window shows the honest empty state.
    func testMissingDescribeIsTheEmptyState() {
        let state = SettingsStateDerivation.derive(pane: .advanced, describe: nil, repos: [])
        XCTAssertEqual(state, .empty)
        XCTAssertEqual(state.sections.count, 0)
        XCTAssertNil(state.live)
    }

    /// The pane catalogue ships exactly the seams the panes own — a new
    /// pane is a deliberate milestone slice, not an accident. (M98's
    /// `shortcuts` entry had been missing from this pin since the pane
    /// landed; M126's `feedback` entry repairs the pin and adds the new
    /// pane.)
    func testPaneCatalogueIsTheSliceMap() {
        XCTAssertEqual(SettingsPane.allCases.map(\.rawValue), [
            "general", "storage", "repositories", "agentsSites", "browsers", "editorsTerminals",
            "notifications", "shortcuts", "privacy", "advanced", "feedback",
        ])
    }

    // MARK: M96 slice 3 — the settings search derivation (T3)

    /// The catalogue/policies fixtures the search rows fold from.
    private func catalogue() -> PlatformCatalogueResult {
        PlatformCatalogueResult(
            agents: [
                AgentCatalogEntry(adapter: "claude", id: "claude", label: "Claude", raycast_only: false),
            ],
            browsers: [
                BrowserCatalogEntry(id: "brave", installed: true, label: "Brave"),
            ],
            terminals: [
                TerminalCatalogEntry(
                    focus_driver: "applescript-tty", id: "iterm2",
                    installed: true, kind: "emulator", label: "iTerm2"
                ),
            ]
        )
    }

    private func policies() -> NotificationPoliciesResult {
        NotificationPoliciesResult(
            active_focus: nil,
            paused: false,
            policies: [
                PolicyPreviewEntry(
                    actions: ["banner"], digest: false, enabled: true,
                    escalates: false, focused_hold: true, id: "legacy-global",
                    kinds: [], rate_limited: false, scope: "global"
                ),
            ]
        )
    }

    /// T3: an empty query answers nothing (the sidebar is the
    /// "everything" view); a query ranks against title + detail only and
    /// never invents a row the daemon did not answer.
    func testSearchDerivationRanksTheServedRows() {
        let empty = SettingsSearchDerivation.hits(
            query: "   ", describe: describe(), catalogue: catalogue(), policies: policies()
        )
        XCTAssertTrue(empty.isEmpty, "a blank query answers nothing")

        let hits = SettingsSearchDerivation.hits(
            query: "iterm", describe: describe(), catalogue: catalogue(), policies: policies()
        )
        XCTAssertEqual(hits.count, 1, "the terminal row matches: \(hits)")
        XCTAssertEqual(hits.first?.pane, .editorsTerminals)
        XCTAssertEqual(hits.first?.title, "iTerm2")

        let sectionHit = SettingsSearchDerivation.hits(
            query: "privacy", describe: describe(), catalogue: catalogue(), policies: policies()
        )
        XCTAssertTrue(
            sectionHit.contains { $0.pane == .advanced && $0.title == "privacy" },
            "the described sections are searchable: \(sectionHit)"
        )
    }

    /// T3: a describe the daemon has not answered yet answers nothing —
    /// search never guesses (INV-15).
    func testSearchWithoutAnswersIsHonest() {
        let hits = SettingsSearchDerivation.hits(
            query: "repos", describe: nil, catalogue: catalogue(), policies: policies()
        )
        XCTAssertTrue(hits.isEmpty, "no describe — no rows")
    }

    // MARK: M96 slice 3 — the settings deep link (T3)

    /// T3: `braid://settings/<pane>` parses to the pane route; every
    /// other host, an unknown pane or a missing pane answers `nil` —
    /// never a guessed route (INV-15).
    func testSettingsDeepLinkParsesThePaneRoute() {
        XCTAssertEqual(
            SettingsDeepLink.parse("braid://settings/privacy"),
            .settings(pane: .privacy)
        )
        XCTAssertEqual(
            SettingsDeepLink.parse("braid://settings/agentsSites"),
            .settings(pane: .agentsSites)
        )
        XCTAssertNil(
            SettingsDeepLink.parse("braid://settings/not-a-pane"),
            "an unknown pane is no route"
        )
        XCTAssertNil(
            SettingsDeepLink.parse("braid://session/web%3Abrave"),
            "the session route stays M95's"
        )
        XCTAssertNil(SettingsDeepLink.parse("https://settings/privacy"), "scheme is pinned")
        XCTAssertNil(SettingsDeepLink.parse("braid://settings/"), "an empty pane is no route")
        XCTAssertEqual(
            SettingsDeepLink.make(pane: .editorsTerminals),
            "braid://settings/editorsTerminals",
            "the canonical link round-trips through parse"
        )
    }
}
