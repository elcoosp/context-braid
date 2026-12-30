// `PaletteStateTests.swift` — the M94 T1/T3/T4 decision-core tests
// (`docs/milestones/M94.md`). The derivation is pure, so every rule is
// pinned off-AppKit: the T1 prefix commands (`>` actions, `@` sessions,
// `#` repos), the fuzzy matcher with the local frecency ranking, the
// recent items for the empty query, the T3 match explanations on session
// results, the T2 quick-toggle plan (A2's previous-project switch), the
// honest empty states and the INV-05 truncation. A1's ≥ 95 % scripted
// scenarios and the T4 < 30 ms first-result budget are measured here.

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class PaletteStateTests: XCTestCase {
    // MARK: Fixtures

    /// One live project with tabs (defaults make every tab addressable).
    private func tab(
        id: Int64, title: String, status: AgentStatus = .working,
        browser: String = "chrome", url: String = "https://claude.ai/chat/x",
        focused: Bool = false, tty: String? = nil, conversation: String? = nil
    ) -> TabContextPayload {
        TabContextPayload(
            browser: browser,
            window_id: 1,
            tab_id: id,
            url: url,
            title: title,
            context_snippet: "",
            status: status,
            updated_at_ms: 1_000,
            is_focused: focused,
            tty: tty,
            conversation_id: conversation
        )
    }

    private func project(
        _ name: String, tabs: [TabContextPayload], branch: String? = nil,
        path: String? = nil, lastCommitTs: Int64 = 1_000
    ) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: name,
            repo_path: path ?? "/repos/\(name)",
            tabs: tabs,
            has_alert: false,
            git_branch: branch ?? "feat/\(name)",
            last_commit_ts: lastCommitTs
        )
    }

    /// The M69 match explanation the T3 results carry.
    private func matchDetail(tabId: Int64, repo: String, reasons: [String]) -> TabMatchDetail {
        TabMatchDetail(
            browser: "chrome", window_id: 1, tab_id: tabId, repo: repo,
            confidence: 0.92, reasons: reasons
        )
    }

    private func artifact(id: String, name: String, repoPath: String?) -> ArtifactSummary {
        ArtifactSummary(
            id: id, name: name, kind: "archive", repoPath: repoPath,
            state: "received", verdict: "pending", createdAtMs: 1_000
        )
    }

    /// Derives with the standard fixture constants (deterministic clock).
    private func derive(
        _ projects: [ProjectWorkspace],
        sessions: [SessionSummary]? = nil,
        artifacts: [ArtifactSummary] = [],
        query: String = "",
        frecency: FrecencyTable = FrecencyTable(),
        paused: Bool = false,
        nowMs: UInt64 = 5_000
    ) -> PaletteState {
        PaletteStateDerivation.derive(
            payload: DashboardPayload(projects: projects, sessions: sessions),
            connection: .live,
            nowMs: nowMs,
            query: query,
            frecency: frecency,
            artifacts: artifacts,
            paused: paused
        )
    }

    // MARK: T1 — the query grammar (prefix commands)

    /// T1: `>` scopes actions, `@` sessions, `#` repos; bare text scopes
    /// everything; whitespace around the prefix is not part of the query.
    func testQueryParsesThePrefixCommands() {
        XCTAssertEqual(PaletteQuery.parse("> pause").scope, .actions)
        XCTAssertEqual(PaletteQuery.parse("> pause").text, "pause")
        XCTAssertEqual(PaletteQuery.parse("@ dock").scope, .sessions)
        XCTAssertEqual(PaletteQuery.parse("@ dock").text, "dock")
        XCTAssertEqual(PaletteQuery.parse("# braid").scope, .repos)
        XCTAssertEqual(PaletteQuery.parse("# braid").text, "braid")
        XCTAssertEqual(PaletteQuery.parse("braid").scope, .all)
        XCTAssertEqual(PaletteQuery.parse("braid").text, "braid")
        // The prefix only scopes when it leads the query.
        XCTAssertEqual(PaletteQuery.parse("a > b").scope, .all)
        XCTAssertEqual(PaletteQuery.parse("").scope, .all)
        XCTAssertEqual(PaletteQuery.parse("   ").text, "")
    }

    /// T1: the scoped queries prune every other kind.
    func testScopedQueriesReturnOnlyTheirKind() {
        let projects = [project("context-braid", tabs: [tab(id: 1, title: "Refactor discovery")])]
        let artifacts = [artifact(id: "art-1", name: "build.zip", repoPath: "/repos/context-braid")]

        let actions = derive(projects, artifacts: artifacts, query: ">")
        XCTAssertFalse(actions.results.isEmpty)
        XCTAssertTrue(actions.results.allSatisfy { $0.kind == .action })

        let sessions = derive(projects, artifacts: artifacts, query: "@ disc")
        XCTAssertTrue(sessions.results.allSatisfy { $0.kind == .session })
        XCTAssertTrue(sessions.results.contains { $0.fullTitle.contains("Refactor discovery") })

        let repos = derive(projects, artifacts: artifacts, query: "# braid")
        XCTAssertTrue(repos.results.allSatisfy { $0.kind == .repo })

        let everything = derive(projects, artifacts: artifacts, query: "braid")
        XCTAssertTrue(everything.results.contains { $0.kind == .repo })
        XCTAssertTrue(everything.results.contains { $0.kind == .action })
    }

    // MARK: T1 — fuzzy matching + frecency ranking

    /// The fuzzy matcher: subsequence matches score, misses return nil,
    /// contiguity and word boundaries win, case is ignored.
    func testFuzzyScoresPreferContiguousBoundaryMatches() {
        let contiguous = FuzzyMatcher.score(query: "disc", haystack: "Refactor the discovery engine")
        let scattered = FuzzyMatcher.score(query: "dsc", haystack: "Refactor the discovery engine")
        XCTAssertNotNil(contiguous)
        XCTAssertNotNil(scattered)
        XCTAssertGreaterThan(contiguous ?? 0, scattered ?? 0, "contiguity outranks scatter")
        XCTAssertNil(FuzzyMatcher.score(query: "zzz", haystack: "Refactor the engine"))
        XCTAssertEqual(
            FuzzyMatcher.score(query: "BRA", haystack: "braid engine"),
            FuzzyMatcher.score(query: "bra", haystack: "braid engine"),
            "matching is case-insensitive"
        )
        XCTAssertNil(FuzzyMatcher.score(query: "", haystack: "braid"))
    }

    /// T1: frecency — repeat selections weigh more, and recency decays
    /// (an old selection weighs less than a fresh one at the same hit
    /// count). The clock rides the call, never `Date()`.
    func testFrecencyWeightsFrequencyAndRecency() {
        var table = FrecencyTable()
        table.bump("repo:alpha", atMs: 1_000)
        table.bump("repo:alpha", atMs: 2_000)
        table.bump("repo:beta", atMs: 2_000)

        let alpha = table.weight("repo:alpha", atMs: 2_000)
        let beta = table.weight("repo:beta", atMs: 2_000)
        XCTAssertGreaterThan(alpha, beta, "two hits outrank one")
        XCTAssertGreaterThan(alpha, 0)

        let fresh = table.weight("repo:beta", atMs: 2_000)
        let stale = table.weight("repo:beta", atMs: 2_000 + 30 * 86_400_000)
        XCTAssertGreaterThan(fresh, stale, "recency decays over the 30-day window")
        XCTAssertEqual(table.weight("repo:gamma", atMs: 2_000), 0, "never-selected weighs nothing")
    }

    /// T1: frecency ranking lifts an equally-scored recent match above an
    /// equally-scored cold one.
    func testFrecencyBreaksFuzzyTies() {
        let projects = [
            project("repo-alpha", tabs: [tab(id: 1, title: "Working session")]),
            project("repo-beta", tabs: [tab(id: 2, title: "Working session")]),
        ]
        var frecency = FrecencyTable()
        frecency.bump("repo:repo-beta", atMs: 4_000)

        let state = derive(projects, query: "repo", frecency: frecency)
        XCTAssertEqual(state.results.first?.id, "repo:repo-beta", "the recent match leads")
        XCTAssertTrue(state.results.contains { $0.id == "repo:repo-alpha" })
    }

    /// T1: the empty query shows the recent items — frecency-ordered,
    /// capped, with never-used items following in feed order.
    func testEmptyQueryShowsTheRecentItems() {
        let projects = [
            project("alpha", tabs: [tab(id: 1, title: "alpha session")]),
            project("beta", tabs: [tab(id: 2, title: "beta session")]),
            project("gamma", tabs: [tab(id: 3, title: "gamma session")]),
        ]
        var frecency = FrecencyTable()
        frecency.bump("repo:gamma", atMs: 4_000)
        frecency.bump("repo:alpha", atMs: 3_000)

        let state = derive(projects, query: "", frecency: frecency)
        let ids = state.results.map(\.id)
        XCTAssertTrue(ids.contains("repo:gamma"))
        XCTAssertTrue(ids.contains("repo:alpha"))
        if let gammaIndex = ids.firstIndex(of: "repo:gamma"),
            let alphaIndex = ids.firstIndex(of: "repo:alpha"),
            let betaIndex = ids.firstIndex(of: "repo:beta") {
            XCTAssertLessThan(gammaIndex, alphaIndex, "the freshest selection leads")
            XCTAssertLessThan(alphaIndex, betaIndex, "unselected items follow in feed order")
        } else {
            XCTFail("the recents pool carries the bumped repos and the feed order")
        }
        XCTAssertLessThanOrEqual(state.results.count, PaletteStateDerivation.recentsLimit)
    }

    // MARK: T1 — per-result actions

    /// T1: every result names its actions; the first is the ⏎ default and
    /// each rides a real client verb (the VM pins the wire separately).
    func testResultsCarryPerResultActions() throws {
        let projects = [project("context-braid", tabs: [tab(id: 1, title: "Refactor discovery")])]
        let artifacts = [artifact(id: "art-1", name: "build.zip", repoPath: "/repos/context-braid")]
        let state = derive(projects, artifacts: artifacts)

        let repo = try XCTUnwrap(state.results.first { $0.id == "repo:context-braid" })
        XCTAssertEqual(repo.actions.first?.id, "editor", "the repo's default action opens the editor")
        XCTAssertTrue(repo.actions.contains { $0.id == "terminal" })
        XCTAssertTrue(repo.actions.contains { $0.id == "mute" })

        let session = try XCTUnwrap(state.results.first { $0.id == "session:context-braid:1:1" })
        XCTAssertEqual(session.actions.first?.id, "focus", "the tab session's default focuses the tab")
        XCTAssertTrue(session.actions.contains { $0.id == "editor" })
        XCTAssertTrue(session.actions.contains { $0.id == "mute" })
        XCTAssertTrue(session.actions.contains { $0.id == "pin" })

        let artifactResult = try XCTUnwrap(state.results.first { $0.id == "artifact:art-1" })
        XCTAssertEqual(artifactResult.actions.first?.id, "editor", "artifacts open their owning repo")
        XCTAssertEqual(artifactResult.evidence, .artifact(id: "art-1", repoPath: "/repos/context-braid"))

        let command = try XCTUnwrap(state.results.first { $0.id == "action:togglePause" })
        XCTAssertEqual(command.actions.first?.id, "run")
        XCTAssertEqual(command.kind, .action)
    }

    /// The action catalogue titles follow the honest state: the pause
    /// command flips with the daemon's paused flag (INV-15, the M92
    /// precedent) and every action + result reads over VoiceOver (A2).
    func testActionCatalogueTitlesAndAccessibility() throws {
        let projects = [project("alpha", tabs: [tab(id: 1, title: "alpha session")])]
        let live = derive(projects, paused: false)
        let pause = try XCTUnwrap(live.results.first { $0.id == "action:togglePause" })
        XCTAssertEqual(pause.title, "Pause ContextBraid")

        let paused = derive(projects, paused: true)
        let resume = try XCTUnwrap(paused.results.first { $0.id == "action:togglePause" })
        XCTAssertEqual(resume.title, "Resume ContextBraid")

        for result in live.results {
            XCTAssertFalse(result.accessibilityLabel.isEmpty)
            XCTAssertFalse(result.fullTitle.isEmpty)
            for action in result.actions {
                XCTAssertFalse(action.title.isEmpty)
            }
        }
        XCTAssertTrue(live.results.contains { $0.id == "action:openCockpit" })
        XCTAssertTrue(live.results.contains { $0.id == "action:openSettings" })
    }

    // MARK: T3 — the matching explanations

    /// T3: tab results integrate the M69 explanations — "why is this tab
    /// here" rides the result's `explanation` line, strongest signal first.
    func testSessionResultsCarryTheMatchExplanation() throws {
        let detail = matchDetail(tabId: 1, repo: "context-braid", reasons: ["branch matches m94/palette", "URL path /repos/context-braid"])
        let withMatch = ProjectWorkspace(
            repo_name: "context-braid",
            repo_path: "/repos/context-braid",
            tabs: [tab(id: 1, title: "Refactor discovery")],
            has_alert: false,
            git_branch: "m94/palette",
            match_details: [detail]
        )
        let state = derive([withMatch])
        let session = try XCTUnwrap(state.results.first { $0.id == "session:context-braid:1:1" })
        XCTAssertEqual(
            session.explanation, "branch matches m94/palette; URL path /repos/context-braid"
        )
    }

    // MARK: T2 — the quick-toggle plan (A2)

    /// T2/A2: the plan targets the previous project — the second most
    /// recent workspace, never the focused one — and carries the browser
    /// and terminal evidence the VM composes into one context switch.
    func testQuickTogglePlanTargetsThePreviousProject() throws {
        let focused = project(
            "alpha",
            tabs: [tab(id: 1, title: "alpha agent", focused: true)],
            lastCommitTs: 9_000
        )
        let previous = project(
            "beta",
            tabs: [tab(id: 2, title: "beta agent", tty: "/dev/ttys004")],
            lastCommitTs: 8_000
        )
        let oldest = project("gamma", tabs: [tab(id: 3, title: "gamma agent")], lastCommitTs: 1_000)

        let state = derive([focused, previous, oldest])
        let plan = try XCTUnwrap(state.quickToggle, "two-plus workspaces produce the toggle plan")
        XCTAssertEqual(plan.repoName, "beta", "the previous project is the toggle target")
        XCTAssertEqual(plan.repoPath, "/repos/beta")
        let browserTab = try XCTUnwrap(plan.browserTab)
        XCTAssertEqual(browserTab.tabId, 2)
        let terminal = try XCTUnwrap(plan.terminal)
        XCTAssertEqual(terminal.tty, "/dev/ttys004", "the target's terminal session rides the plan")
    }

    /// A2: the focused repo is excluded even when it is not the most
    /// recent, so the toggle always lands on "the previous" context.
    func testQuickToggleExcludesTheFocusedWorkspace() throws {
        let recent = project("alpha", tabs: [tab(id: 1, title: "alpha agent")], lastCommitTs: 9_000)
        let focused = project(
            "beta",
            tabs: [tab(id: 2, title: "beta agent", focused: true)],
            lastCommitTs: 8_000
        )
        let previous = project("gamma", tabs: [tab(id: 3, title: "gamma agent")], lastCommitTs: 1_000)

        let state = derive([recent, focused, previous])
        let plan = try XCTUnwrap(state.quickToggle)
        XCTAssertEqual(plan.repoName, "alpha", "the toggle skips beta (focused) and lands on alpha")
    }

    /// Fewer than two distinct workspaces → no toggle plan (honest nil,
    /// never a plan that toggles onto itself).
    func testQuickToggleNeedsTwoWorkspaces() {
        let alone = project("alpha", tabs: [tab(id: 1, title: "alpha agent")])
        XCTAssertNil(derive([alone]).quickToggle)
        XCTAssertNil(derive([]).quickToggle)
    }

    // MARK: A1 — the scripted scenarios (≥ 95 %)

    /// A1: "Typing 3 characters finds the intended target in ≥ 95 % of
    /// scripted scenarios." Each scenario is a fixed (query, intended id)
    /// pair over one scripted dashboard; the intended target must lead.
    func testThreeCharacterScenariosFindTheIntendedTarget() {
        let projects = scriptedDashboard()
        let artifacts = [
            artifact(id: "art-1", name: "discovery-fix.patch", repoPath: "/repos/context-braid"),
            artifact(id: "art-2", name: "boot-image.zip", repoPath: "/repos/kernel"),
        ]
        let sessions: [SessionSummary]? = [
            SessionSummary(
                agent_id: "gemini-cli", archived: false, artifact_count: 0,
                conversation_id: "conv-notes", id: "cli:gemini-cli|conv-notes",
                kind: .cli, last_activity_ms: 2_000, profile: nil,
                repo: "/repos/notes-app", started_at_ms: 1_000,
                status: .live, title: "notes migration", turn_count: 3
            )
        ]

        let scenarios: [(query: String, intended: String)] = [
            ("con", "repo:context-braid"),
            ("ker", "repo:kernel"),
            ("dot", "repo:dotfiles"),
            ("not", "repo:notes-app"),
            ("inf", "repo:infra-terraform"),
            ("ref", "session:context-braid:1:1"),
            ("dis", "artifact:art-1"),
            ("boot", "artifact:art-2"),
            ("fix", "artifact:art-1"),
            ("gem", "session:cli:gemini-cli|conv-notes"),
            ("app", "session:cli:gemini-cli|conv-notes"),
            ("brew", "session:dotfiles:1:2"),
            ("fire", "session:kernel:1:3"),
            ("play", "session:notes-app:1:4"),
            ("plan", "session:infra-terraform:1:5"),
            ("zed", "session:context-braid:1:6"),
            ("velo", "session:kernel:1:7"),
            ("sync", "session:notes-app:1:4"),
            ("tfe", "session:infra-terraform:1:5"),
            ("ter", "repo:infra-terraform"),
            ("kpa", "repo:kernel"),
            ("ope", "action:openCockpit"),
            ("set", "action:openSettings"),
            ("pau", "action:togglePause"),
            ("pat", "action:togglePause"),
        ]
        var hits = 0
        for scenario in scenarios {
            let state = derive(projects, sessions: sessions, artifacts: artifacts, query: scenario.query)
            let lead = state.results.first?.id
            if lead == scenario.intended {
                hits += 1
            } else {
                XCTFail(
                    "scenario '\(scenario.query)' expected \(scenario.intended) to lead, got \(lead ?? "nil")"
                )
            }
        }
        let ratio = Double(hits) / Double(scenarios.count)
        XCTAssertGreaterThanOrEqual(ratio, 0.95, "A1: the 3-character hit rate must clear 95 %")
    }

    // MARK: T4 — the latency budget

    /// T4: "first result < 30 ms after keystroke." The open path is one
    /// synchronous derivation over the folded dashboard; this pins its
    /// cost at the M93 A1 scale (50 workspaces × 5 tabs = 250 sessions)
    /// with a query that scores the whole haystack — the worst case.
    func testDerivationStaysInsideTheThirtyMillisecondBudget() throws {
        var loads = [Double](repeating: 0, count: 3)
        let sampled = getloadavg(&loads, 3)
        try XCTSkipIf(sampled > 0 && loads[0] > 8, "host load \(loads[0]) > 8; timing not comparable")
        var projects: [ProjectWorkspace] = []
        for repo in 0..<50 {
            projects.append(
                project(
                    "repo-\(repo)",
                    tabs: (0..<5).map { index in
                        tab(
                            id: Int64(index + 1),
                            title: "Session \(repo)-\(index) — the discovery engine works the plan",
                            status: index % 2 == 0 ? .working : .idle
                        )
                    }
                )
            )
        }
        var artifacts: [ArtifactSummary] = []
        for index in 0..<100 {
            artifacts.append(artifact(id: "art-\(index)", name: "capture-\(index).zip", repoPath: "/repos/repo-0"))
        }

        let start = Date()
        let state = derive(projects, artifacts: artifacts, query: "the")
        let elapsedMs = Date().timeIntervalSince(start) * 1000

        XCTAssertGreaterThan(state.results.count, 0)
        XCTAssertLessThanOrEqual(
            state.results.count, PaletteStateDerivation.maxResults, "the palette caps its result list"
        )
        XCTAssertLessThan(
            elapsedMs, Double(PaletteStateDerivation.latencyBudgetMs),
            "T4: the first result must render inside 30 ms"
        )
    }

    // MARK: The honest empty states (INV-15)

    func testEmptyStatesAreHonest() {
        let alone = project("alpha", tabs: [tab(id: 1, title: "alpha session")])

        let disconnected = PaletteStateDerivation.derive(
            payload: DashboardPayload(projects: [], sessions: nil),
            connection: .failed("socket missing"),
            nowMs: 1, query: "", frecency: FrecencyTable(), artifacts: [], paused: false
        )
        XCTAssertEqual(disconnected.emptyState, .disconnected("socket missing"))
        XCTAssertTrue(disconnected.results.isEmpty)

        let firstRun = derive([])
        XCTAssertEqual(firstRun.emptyState, .noData, "live with nothing tracked is honest first-run")

        let populated = derive([alone])
        XCTAssertEqual(populated.emptyState, .populated)
        XCTAssertFalse(populated.accessibilityLabel.isEmpty)

        let noMatches = derive([alone], query: "zzz")
        XCTAssertEqual(noMatches.emptyState, .noMatches)
        XCTAssertTrue(noMatches.results.isEmpty)
    }

    // MARK: INV-05 — truncation

    /// INV-05: result titles truncate at the invariant budget; the full
    /// text stays on `fullTitle` for the tooltip and VoiceOver.
    func testResultTitlesTruncateButKeepTheFullText() throws {
        let long = "explain the race condition in the sync worker when the alarm fires during a streaming turn"
        let projects = [project("alpha", tabs: [tab(id: 1, title: long)])]
        let state = derive(projects, query: "race")
        let session = try XCTUnwrap(state.results.first { $0.kind == .session })
        XCTAssertLessThanOrEqual(session.title.count, PaletteStateDerivation.titleLimit)
        XCTAssertTrue(session.title.hasSuffix("…"))
        XCTAssertTrue(session.fullTitle.contains(long))
    }

    // MARK: The result cap

    /// The palette never renders an unbounded list: matches cap at 20.
    func testResultsCapAtTwenty() {
        var projects: [ProjectWorkspace] = []
        for repo in 0..<30 {
            projects.append(
                project("repo-\(repo)", tabs: [tab(id: 1, title: "shared needle \(repo)")])
            )
        }
        let state = derive(projects, query: "needle")
        XCTAssertEqual(state.results.count, PaletteStateDerivation.maxResults)
    }

    // MARK: The scripted A1 dashboard

    /// One deterministic dashboard the A1 scenarios run against: five
    /// repos with distinct names/titles so every 3-character query has a
    /// single clear winner.
    private func scriptedDashboard() -> [ProjectWorkspace] {
        [
            project(
                "context-braid",
                tabs: [
                    tab(
                        id: 1, title: "Refactor the discovery engine",
                        url: "https://claude.ai/chat/discovery"
                    ),
                    tab(
                        id: 6, title: "Zed pairing on the palette",
                        browser: "zed", url: "file:///repos/context-braid"
                    ),
                ],
                branch: "m94/palette"
            ),
            project(
                "kernel",
                tabs: [
                    tab(
                        id: 3, title: "Firewall boot harness",
                        url: "https://chatgpt.com/c/kernel-notes"
                    ),
                    tab(
                        id: 7, title: "Terminal velocity",
                        browser: "chrome", url: "https://gemini.google.com/terminal",
                        tty: "/dev/ttys002"
                    ),
                ],
                branch: "packaging"
            ),
            project(
                "dotfiles",
                tabs: [tab(id: 2, title: "Brewfile refresh", url: "https://claude.ai/chat/dots")],
                branch: "main"
            ),
            project(
                "notes-app",
                tabs: [tab(id: 4, title: "Playlist sync", url: "https://claude.ai/chat/notes")],
                branch: "main"
            ),
            project(
                "infra-terraform",
                tabs: [
                    tab(
                        id: 5, title: "Planned migration",
                        url: "https://claude.ai/chat/tfplan"
                    )
                ],
                branch: "eu-west"
            ),
        ]
    }
}
