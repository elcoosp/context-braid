// `URLActionTests.swift` — the M99 T1 grammar tests
// (`docs/milestones/M99.md`). The full `braid://` scheme surface: every
// route parses through the one `BraidURLAction.parse` entry point, the
// M95/M96 session/settings grammars keep working unchanged, unknown
// hosts and malformed targets are rejected (never a guessed route,
// INV-15), and the confirmation classification pins T1's
// "confirmation for state-changing actions from untrusted sources".
//
// A2 rides here too: the seeded fuzz loop throws a hostile corpus and
// randomly generated garbage at the parser — it must answer `nil` or a
// structurally valid action, never crash and never leak an oversized,
// control-bearing or traversal target through.

import BraidClient
import XCTest

@testable import BraidUI

final class URLActionTests: XCTestCase {
    // MARK: Every route parses (T1: focus/open/mute/jump/cycle/session/artifact)

    func testParsesEveryActionRoute() {
        XCTAssertEqual(
            BraidURLAction.parse("braid://focus/my-repo"),
            .focusRepo(name: "my-repo")
        )
        XCTAssertEqual(
            BraidURLAction.parse("braid://open//Users/dev/Repos/my-repo"),
            .openRepo(path: "/Users/dev/Repos/my-repo")
        )
        XCTAssertEqual(
            BraidURLAction.parse("braid://mute/my-repo"),
            .muteRepo(name: "my-repo")
        )
        XCTAssertEqual(BraidURLAction.parse("braid://jump"), .jumpToAlert)
        XCTAssertEqual(BraidURLAction.parse("braid://cycle"), .cycleProject)
        XCTAssertEqual(
            BraidURLAction.parse("braid://artifact/art-0123456789ab-fix-login"),
            .artifact(id: "art-0123456789ab-fix-login")
        )
    }

    func testRoutesSessionAndSettingsToTheExistingGrammars() {
        // The M95 session route and the M96 settings route keep parsing
        // through their own grammars — M99 routes them, it does not
        // re-specify them.
        XCTAssertEqual(
            BraidURLAction.parse("braid://session/web%3Abrave"),
            .session(id: "web:brave")
        )
        XCTAssertEqual(
            BraidURLAction.parse("braid://settings/privacy"),
            .settings(pane: .privacy)
        )
        XCTAssertEqual(SessionDeepLink.make(id: "web:brave"), "braid://session/web%3Abrave")
    }

    func testSchemeAndHostAreCaseInsensitiveButTargetsAreNot() {
        XCTAssertEqual(
            BraidURLAction.parse("BRAID://FOCUS/my-repo"),
            .focusRepo(name: "my-repo")
        )
        XCTAssertEqual(
            BraidURLAction.parse("Braid://Jump"),
            .jumpToAlert
        )
        // The target keeps its case (repo names and paths are
        // case-sensitive on the daemon side).
        XCTAssertEqual(
            BraidURLAction.parse("braid://focus/My-Repo"),
            .focusRepo(name: "My-Repo")
        )
    }

    func testPercentEncodedTargetsDecode() {
        XCTAssertEqual(
            BraidURLAction.parse("braid://focus/my%20repo"),
            .focusRepo(name: "my repo")
        )
        XCTAssertEqual(
            BraidURLAction.parse("braid://open//Users/dev/My%20Repos/proj"),
            .openRepo(path: "/Users/dev/My Repos/proj")
        )
    }

    // MARK: Validation rejects malformed input (A2)

    func testUnknownHostsAreRejected() {
        XCTAssertNil(BraidURLAction.parse("braid://explode/repo"), "unknown action")
        XCTAssertNil(BraidURLAction.parse("braid://"), "no host at all")
        XCTAssertNil(BraidURLAction.parse("https://focus/repo"), "scheme is pinned")
        XCTAssertNil(BraidURLAction.parse("contextbraid://focus/repo"), "scheme is pinned")
        XCTAssertNil(BraidURLAction.parse(""), "not a URL")
        XCTAssertNil(BraidURLAction.parse("braid"), "not a URL")
    }

    func testEmptyAndOversizedTargetsAreRejected() {
        XCTAssertNil(BraidURLAction.parse("braid://focus/"), "empty target")
        XCTAssertNil(BraidURLAction.parse("braid://focus"), "no target at all")
        XCTAssertNil(BraidURLAction.parse("braid://open/"), "empty path")
        let oversized = String(repeating: "a", count: 513)
        XCTAssertNil(BraidURLAction.parse("braid://focus/\(oversized)"), "over the 512-byte bound")
        let atTheBound = String(repeating: "a", count: 512)
        XCTAssertEqual(
            BraidURLAction.parse("braid://focus/\(atTheBound)"),
            .focusRepo(name: atTheBound)
        )
    }

    func testControlCharactersAndTraversalAreRejected() {
        XCTAssertNil(BraidURLAction.parse("braid://focus/a\nb"), "newline")
        XCTAssertNil(BraidURLAction.parse("braid://focus/a\tb"), "tab")
        XCTAssertNil(
            BraidURLAction.parse("braid://open//Users/dev/../etc"),
            "parent traversal"
        )
        XCTAssertNil(BraidURLAction.parse("braid://open/relative/path"), "paths are absolute")
        XCTAssertNil(
            BraidURLAction.parse("braid://artifact/art../../etc/passwd"),
            "traversal inside an artifact id"
        )
    }

    func testRepoNameRoutesRejectSlashes() {
        XCTAssertNil(BraidURLAction.parse("braid://focus/a/b"), "names have no path")
        XCTAssertNil(BraidURLAction.parse("braid://mute/a/b"), "names have no path")
    }

    func testJumpAndCycleRejectTargets() {
        XCTAssertNil(BraidURLAction.parse("braid://jump/repo"), "no target on jump")
        XCTAssertNil(BraidURLAction.parse("braid://cycle/repo"), "no target on cycle")
    }

    func testArtifactIdsKeepTheGeneratedCharset() {
        XCTAssertNil(BraidURLAction.parse("braid://artifact/not an id"), "space")
        XCTAssertNil(BraidURLAction.parse("braid://artifact/art|pipe"), "pipe is not id text")
        XCTAssertNil(BraidURLAction.parse("braid://artifact/"), "empty id")
    }

    // MARK: T1's confirmation classification

    func testRequiresConfirmationClassifiesTheStateChangingRoutes() {
        // State-changing: an editor launch and a daemon policy mutation,
        // plus the artifact route (it opens the artifact's repository).
        XCTAssertTrue(BraidURLAction.parse("braid://open//tmp/repo")!.requiresConfirmation)
        XCTAssertTrue(BraidURLAction.parse("braid://mute/repo")!.requiresConfirmation)
        XCTAssertTrue(BraidURLAction.parse("braid://artifact/art-0123456789ab-x")!.requiresConfirmation)
        // Focus-class and read-only navigation: window hand-offs and
        // in-app routes never change daemon or machine state.
        XCTAssertFalse(BraidURLAction.parse("braid://focus/repo")!.requiresConfirmation)
        XCTAssertFalse(BraidURLAction.parse("braid://jump")!.requiresConfirmation)
        XCTAssertFalse(BraidURLAction.parse("braid://cycle")!.requiresConfirmation)
        XCTAssertFalse(BraidURLAction.parse("braid://session/web:brave")!.requiresConfirmation)
        XCTAssertFalse(BraidURLAction.parse("braid://settings/privacy")!.requiresConfirmation)
    }

    // MARK: Builders round trip

    func testBuildersRoundTripAllActions() {
        let actions: [BraidURLAction] = [
            .focusRepo(name: "my repo"),
            .openRepo(path: "/Users/dev/My Repos/proj"),
            .openRepo(path: "~/Repos/proj"),
            .muteRepo(name: "my-repo"),
            .jumpToAlert,
            .cycleProject,
            .session(id: "web:brave|default|abc"),
            .settings(pane: .privacy),
            .artifact(id: "art-0123456789ab-fix-login"),
        ]
        for action in actions {
            guard let link = action.link else {
                XCTFail("every action builds a link: \(action)")
                continue
            }
            XCTAssertEqual(BraidURLAction.parse(link), action, "round trip for \(link)")
        }
    }

    func testSessionAndSettingsBuildersStayTheCanonicalOnes() {
        // The M95/M96 grammars keep owning their canonical link shapes.
        XCTAssertEqual(
            BraidURLAction.session(id: "web:brave").link,
            SessionDeepLink.make(id: "web:brave")
        )
        XCTAssertEqual(
            BraidURLAction.settings(pane: .privacy).link,
            SettingsDeepLink.make(pane: .privacy)
        )
    }

    // MARK: A2 — the seeded fuzz loop

    /// A deterministic LCG so failures reproduce exactly (M24's
    /// deterministic-test rule): no dependence on system randomness.
    private struct SeededRandom {
        private var state: UInt64

        init(seed: UInt64) {
            state = seed &+ 0x9E37_79B9_7F4A_7C15
        }

        mutating func next() -> UInt64 {
            state = 6_364_136_223_846_793_005 &* state &+ 1_442_695_040_888_963_407
            return state
        }

        mutating func pick(_ count: Int) -> Int {
            Int(next() % UInt64(max(count, 1)))
        }
    }

    /// The hostile corpus: every family of malformed URL an untrusted
    /// source may hand the handler (A2).
    private static let hostileCorpus: [String] = [
        "braid://",
        "braid:/focus",
        "braid://focus",
        "braid://focus/",
        "braid://focus//",
        "braid://FOCUS/..",
        "braid://focus/%2e%2e",
        "braid://focus/%2e%2e/%2fetc",
        "braid://open/%2e%2e%2f%2e%2e%2fetc%2fshadow",
        "braid://open//etc//shadow",
        "braid://open///etc/passwd",
        "braid://focus/%00",
        "braid://focus/repo%0A",
        "braid://focus/repo%0D%0A",
        "braid://focus/%FF%FE",
        "braid://session/%00",
        "braid://artifact/../../secret",
        "braid://artifact/%2e%2e%2f",
        "braid://jump/../../",
        "braid://cycle?repo=x",
        "braid://focus/repo?mute=1#frag",
        "braid://settings/../session",
        "braid://settings/%2e%2e",
        "braid://session/web%3A%00x",
        "BRAID://OPEN/%C0%AF",
        "braid://focus/\u{202E}repotuoy",
        "braid://focus/" + String(repeating: "a", count: 10_000),
        "braid://open/" + String(repeating: "/x", count: 400),
        "braid://" + String(repeating: "focus/", count: 300),
        "https://focus/repo",
        "javascript://focus/repo",
        "file:///etc/passwd",
        "braid://focus/repo extra",
        "braid://focus/repo",
    ]

    func testFuzzCorpusNeverCrashesAndNeverLeaksInvalidTargets() {
        for raw in Self.hostileCorpus {
            let parsed = BraidURLAction.parse(raw)
            if let parsed {
                tryAssertStructurallyValid(parsed, from: raw)
            }
        }
    }

    func testSeededFuzzLoopOverGeneratedGarbage() {
        let alphabet = Array("abcABC0123456789-_.~%/?#:&=| \t\n\\\"'<>[]{}")
        let hosts = ["focus", "open", "mute", "jump", "cycle", "session",
                     "settings", "artifact", "unknown", "", "FOCUS", ".."]
        var rng = SeededRandom(seed: 99)
        for _ in 0..<2_000 {
            var raw = "braid://"
            raw += hosts[rng.pick(hosts.count)]
            let targetLength = rng.pick(40)
            if targetLength > 0 {
                raw += "/"
                for _ in 0..<targetLength {
                    raw.append(alphabet[rng.pick(alphabet.count)])
                }
            }
            if rng.pick(4) == 0 {
                raw += String(repeating: "a", count: rng.pick(600))
            }
            let parsed = BraidURLAction.parse(raw)
            if let parsed {
                tryAssertStructurallyValid(parsed, from: raw)
            }
        }
    }

    /// Every accepted answer must satisfy the grammar's structural
    /// guarantees — this is what "validate input" means (A2).
    private func tryAssertStructurallyValid(_ action: BraidURLAction, from raw: String) {
        switch action {
        case let .focusRepo(name), let .muteRepo(name):
            XCTAssertFalse(name.isEmpty, "\(raw)")
            XCTAssertFalse(name.contains("/"), "\(raw)")
            XCTAssertLessThanOrEqual(name.utf8.count, 512, "\(raw)")
            XCTAssertFalse(name.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) }, "\(raw)")
        case let .openRepo(path):
            XCTAssertFalse(path.isEmpty, "\(raw)")
            XCTAssertTrue(path.hasPrefix("/") || path.hasPrefix("~"), "\(raw)")
            XCTAssertFalse(
                path.split(separator: "/").contains(".."),
                "\(raw)"
            )
            XCTAssertLessThanOrEqual(path.utf8.count, 512, "\(raw)")
        case let .artifact(id):
            XCTAssertFalse(id.isEmpty, "\(raw)")
            XCTAssertFalse(id.contains("/"), "\(raw)")
            let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.")
            XCTAssertTrue(allowed.isSuperset(of: CharacterSet(charactersIn: id)), "\(raw)")
        case let .session(id):
            XCTAssertFalse(id.isEmpty, "\(raw)")
        case .settings:
            break // the pane came from the M96 grammar's own vocabulary
        case .jumpToAlert, .cycleProject:
            break // no target to validate
        }
    }

    // MARK: The execution seam (the shared client surface)

    func testPerformRidesTheRecordedClientCalls() async throws {
        let fake = BraidClientFake()
        try await fake.perform(
            .focusTab(browser: "brave", windowId: 7, tabId: 42), socketPath: "/tmp/unused.sock"
        )
        try await fake.perform(
            .openEditor(path: "/Users/dev/Repos/alpha"), socketPath: "/tmp/unused.sock"
        )
        try await fake.perform(.muteRepo(name: "alpha"), socketPath: "/tmp/unused.sock")
        XCTAssertEqual(
            fake.focusCalls.map { "\($0.browser)|\($0.windowId)|\($0.tabId)" },
            ["brave|7|42"]
        )
        XCTAssertEqual(fake.openCalls.map(\.path), ["/Users/dev/Repos/alpha"])
        let now = UInt64(Date().timeIntervalSince1970 * 1000)
        XCTAssertGreaterThanOrEqual(fake.mutes["alpha"] ?? 0, now + 8 * 60 * 60 * 1000 - 5_000, "the mute window is 8 h")
        XCTAssertLessThanOrEqual(fake.mutes["alpha"] ?? 0, now + 8 * 60 * 60 * 1000 + 5_000, "the mute window is 8 h")
    }

    func testPerformHonestFailuresThrow() async throws {
        let fake = BraidClientFake()
        do {
            try await fake.perform(.unknownRepository(name: "ghost"), socketPath: "/tmp/unused.sock")
            XCTFail("an unknown repository is an honest failure, never a silent ok")
        } catch {
            // The typed transport error carries the name the URL named.
            XCTAssertTrue("\(error)".contains("ghost"))
        }
        do {
            try await fake.perform(
                .unassignedArtifact(id: "art-0123456789ab-x"), socketPath: "/tmp/unused.sock"
            )
            XCTFail("an unassigned artifact is an honest failure")
        } catch {
            XCTAssertTrue("\(error)".contains("no repository"))
        }
    }

    // MARK: The resolver (the decision the app's router executes)

    /// One workspace with tabs the focus route resolves.
    private func workspace(
        name: String,
        tabs: [TabContextPayload] = []
    ) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: name,
            repo_path: "/Users/dev/Repos/\(name)",
            tabs: tabs,
            has_alert: false
        )
    }

    private func tab(
        browser: String = "brave",
        windowId: Int64 = 7,
        tabId: Int64 = 42,
        isFocused: Bool = false,
        updatedAt: UInt64 = 0
    ) -> TabContextPayload {
        TabContextPayload(
            browser: browser,
            window_id: windowId,
            tab_id: tabId,
            url: "https://chat.example",
            title: "Chat",
            context_snippet: "",
            status: .idle,
            updated_at_ms: updatedAt,
            is_focused: isFocused
        )
    }

    private func artifact(id: String, repoPath: String?) -> ArtifactSummary {
        ArtifactSummary(id: id, name: "drop.zip", kind: "archive", repoPath: repoPath)
    }

    func testFocusResolvesToTheFocusedTab() {
        let resolved = BraidURLActionResolver.resolve(
            .focusRepo(name: "alpha"),
            payload: DashboardPayload(
                projects: [
                    workspace(name: "alpha", tabs: [
                        tab(windowId: 1, tabId: 11, updatedAt: 100),
                        tab(windowId: 2, tabId: 22, isFocused: true, updatedAt: 50),
                    ])
                ],
                sessions: nil
            ),
            artifacts: []
        )
        XCTAssertEqual(resolved, .focusTab(browser: "brave", windowId: 2, tabId: 22))
    }

    func testFocusFallsBackToTheNewestTabThenTheEditor() {
        let newest = BraidURLActionResolver.resolve(
            .focusRepo(name: "alpha"),
            payload: DashboardPayload(
                projects: [
                    workspace(name: "alpha", tabs: [
                        tab(windowId: 1, tabId: 11, updatedAt: 100),
                        tab(windowId: 2, tabId: 22, updatedAt: 300),
                    ])
                ],
                sessions: nil
            ),
            artifacts: []
        )
        XCTAssertEqual(newest, .focusTab(browser: "brave", windowId: 2, tabId: 22))
        let editor = BraidURLActionResolver.resolve(
            .focusRepo(name: "alpha"),
            payload: DashboardPayload(
                projects: [workspace(name: "alpha")],
                sessions: nil
            ),
            artifacts: []
        )
        XCTAssertEqual(editor, .openEditor(path: "/Users/dev/Repos/alpha"))
    }

    func testFocusUnknownRepositoryIsHonest() {
        let resolved = BraidURLActionResolver.resolve(
            .focusRepo(name: "ghost"),
            payload: DashboardPayload(projects: [], sessions: nil),
            artifacts: []
        )
        XCTAssertEqual(resolved, .unknownRepository(name: "ghost"))
    }

    func testArtifactResolvesThroughTheCatalogue() {
        let found = BraidURLActionResolver.resolve(
            .artifact(id: "art-0123456789ab-fix"),
            payload: DashboardPayload(projects: [], sessions: nil),
            artifacts: [artifact(id: "art-0123456789ab-fix", repoPath: "/Users/dev/Repos/alpha")]
        )
        XCTAssertEqual(found, .openEditor(path: "/Users/dev/Repos/alpha"))
        let orphan = BraidURLActionResolver.resolve(
            .artifact(id: "art-0123456789ab-fix"),
            payload: DashboardPayload(projects: [], sessions: nil),
            artifacts: [artifact(id: "art-0123456789ab-fix", repoPath: nil)]
        )
        XCTAssertEqual(orphan, .unassignedArtifact(id: "art-0123456789ab-fix"))
        let unknown = BraidURLActionResolver.resolve(
            .artifact(id: "art-0123456789ab-ghost"),
            payload: DashboardPayload(projects: [], sessions: nil),
            artifacts: []
        )
        XCTAssertEqual(unknown, .unknownArtifact(id: "art-0123456789ab-ghost"))
    }

    func testPassThroughAndNavigationResolutions() {
        let payload = DashboardPayload(projects: [], sessions: nil)
        XCTAssertEqual(
            BraidURLActionResolver.resolve(.openRepo(path: "/tmp/r"), payload: payload, artifacts: []),
            .openEditor(path: "/tmp/r")
        )
        XCTAssertEqual(
            BraidURLActionResolver.resolve(.muteRepo(name: "r"), payload: payload, artifacts: []),
            .muteRepo(name: "r")
        )
        XCTAssertEqual(
            BraidURLActionResolver.resolve(.jumpToAlert, payload: payload, artifacts: []),
            .jumpToAlert
        )
        XCTAssertEqual(
            BraidURLActionResolver.resolve(.cycleProject, payload: payload, artifacts: []),
            .cycleProject
        )
        XCTAssertEqual(
            BraidURLActionResolver.resolve(.session(id: "web:one"), payload: payload, artifacts: []),
            .openSession(id: "web:one")
        )
        XCTAssertEqual(
            BraidURLActionResolver.resolve(.settings(pane: .privacy), payload: payload, artifacts: []),
            .openSettings(pane: .privacy)
        )
    }
}
