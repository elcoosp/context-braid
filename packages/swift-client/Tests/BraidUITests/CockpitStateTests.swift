// `CockpitStateTests.swift` — the M93 acceptance criteria pinned as tests
// (`docs/milestones/M93.md`). Each test quotes the criterion it verifies:
//
// > **T1.** Layout: search field, filters (attention/working/ZIP/artifacts/
// >         muted), grouped list repo → worktree → sessions with status
// >         glyphs, branch, dirty count, CI/PR badges, last activity.
// > **T2.** Keyboard: … type-to-filter; Quick Look-style detail pane.
// > **T3.** Virtualized list, diffed updates without flicker, selection
// >         persistence across updates.
// > **T4.** Empty states and first-run states.
// > **A1.** Opening via hotkey shows data in < 100 ms (cached) and remains
// >         smooth at 200 sessions.
// > **A3.** Selection stays stable when background updates reorder rows.
//
// The derivation is the pure core, so all of this runs off-AppKit with an
// injected clock (M24's fake rule) — the `MenuBarStateTests` precedent.

import BraidClient
import XCTest

@testable import BraidUI

/// Builds one main-checkout project; every M93 T1 badge is reachable
/// through the parameters.
private func project(
    _ name: String,
    tabs: [TabContextPayload]? = nil,
    branch: String? = "main",
    dirtyFiles: Int? = nil,
    mutedUntilMs: UInt64? = nil,
    branchCi: BranchCiPayload? = nil,
    pullRequest: PrPayload? = nil,
    favoriteEditor: String? = nil,
    lastCommitTs: Int64? = nil,
    worktreeOf: String? = nil,
    worktreeBranch: String? = nil,
    matchDetails: [TabMatchDetail]? = nil
) -> ProjectWorkspace {
    ProjectWorkspace(
        repo_name: name,
        repo_path: "/repos/\(name)",
        tabs: tabs ?? [],
        has_alert: false,
        git_branch: branch,
        dirty_files: dirtyFiles,
        favorite_editor: favoriteEditor,
        last_commit_ts: lastCommitTs,
        muted_until_ms: mutedUntilMs,
        worktree_of: worktreeOf,
        worktree_branch: worktreeBranch,
        branch_ci: branchCi,
        pull_request: pullRequest,
        match_details: matchDetails
    )
}

/// Builds one browser tab session.
private func tab(
    id: Int64,
    title: String = "Refactor the feed",
    status: AgentStatus = .working,
    url: String = "https://claude.ai/chat/row",
    tty: String? = nil
) -> TabContextPayload {
    TabContextPayload(
        browser: "chrome",
        window_id: 1,
        tab_id: id,
        url: url,
        title: title,
        context_snippet: "",
        status: status,
        updated_at_ms: 1_766_000_000_000
    )
}

/// Builds one M72 CLI session bound to a repo path.
private func cliSession(
    id: String, repoPath: String?, title: String = "cargo test", status: SessionStatus = .live,
    archived: Bool = false
) -> SessionSummary {
    SessionSummary(
        agent_id: "codex",
        archived: archived,
        artifact_count: 0,
        conversation_id: "conv-\(id)",
        id: id,
        kind: .cli,
        last_activity_ms: 1_766_000_001_000,
        profile: nil,
        repo: repoPath,
        started_at_ms: 1_766_000_000_000,
        status: status,
        title: title,
        turn_count: 3
    )
}

private func derive(
    _ projects: [ProjectWorkspace],
    sessions: [SessionSummary]? = nil,
    connection: ConnectionState = .live,
    nowMs: UInt64 = 1_766_000_061_000,
    search: String = "",
    filters: Set<CockpitFilter> = [],
    selection: String? = nil,
    artifacts: [ArtifactSummary] = []
) -> CockpitState {
    CockpitStateDerivation.derive(
        payload: DashboardPayload(projects: projects, sessions: sessions),
        connection: connection,
        nowMs: nowMs,
        search: search,
        filters: filters,
        selection: selection,
        artifacts: artifacts
    )
}

final class CockpitStateTests: XCTestCase {
    // MARK: T1 — the grouped outline

    /// T1: "grouped list repo → worktree → sessions with status glyphs,
    /// branch, dirty count, CI/PR badges, last activity" — every badge
    /// lands on the row the outline renders.
    func testGroupedListCarriesEveryT1Badge() throws {
        let alpha = project(
            "alpha",
            tabs: [tab(id: 1), tab(id: 2, title: "Waiting on review", status: .needsAttention)],
            branch: "feat/alpha",
            dirtyFiles: 3,
            branchCi: BranchCiPayload(branch: "feat/alpha", state: "failure"),
            pullRequest: PrPayload(
                number: 12, title: "The alpha change", url: "https://github.com/a/b/pull/12",
                state: "open", review_decision: "approved", head_branch: "feat/alpha"
            ),
            lastCommitTs: 1_766_000_000_000,
            matchDetails: [
                TabMatchDetail(
                    browser: "chrome", window_id: 1, tab_id: 1, repo: "alpha",
                    confidence: 0.9, reasons: ["cwd path contains repo name"]
                )
            ]
        )
        let worktree = project(
            "alpha-featx",
            tabs: [tab(id: 9, title: "Worktree agent", status: .idle)],
            worktreeOf: "alpha",
            worktreeBranch: "feat/x"
        )
        let state = derive(
            [alpha, worktree],
            sessions: [cliSession(id: "cli-1", repoPath: "/repos/alpha")]
        )

        XCTAssertEqual(state.groups.count, 1, "the worktree folds into its parent group")
        let group = try XCTUnwrap(state.groups.first)
        XCTAssertEqual(group.repo, "alpha")
        XCTAssertEqual(group.failing, true, "the CI failure badge rides the group")
        XCTAssertEqual(group.prBadge, "#12", "the open-PR badge rides the group")
        XCTAssertEqual(group.dirtyCount, 3)

        // Display order: repo header, worktree row, worktree sessions,
        // main-checkout tab sessions, then the M72 CLI session.
        let kinds = group.rows.map(\.kind)
        XCTAssertEqual(kinds.first, .repo)
        XCTAssertEqual(kinds[1], .worktree)
        XCTAssertEqual(kinds[2], .session)
        XCTAssertEqual(kinds[3], .session)
        XCTAssertEqual(kinds.last, .session)

        let repoRow = try XCTUnwrap(group.rows.first)
        XCTAssertEqual(repoRow.glyph, "✗", "a failing branch renders the CI glyph")
        XCTAssertTrue(repoRow.detail?.contains("3 modified files") ?? false)
        XCTAssertTrue(repoRow.detail?.contains("commit") ?? false, "last activity renders")

        let worktreeRow = try XCTUnwrap(group.rows[1])
        XCTAssertEqual(worktreeRow.branch, "feat/x", "the worktree row carries its branch")
        XCTAssertEqual(worktreeRow.glyph, "⑂")

        let attentionRow = try XCTUnwrap(
            group.rows.first { $0.fullTitle.contains("Waiting on review") }
        )
        XCTAssertEqual(attentionRow.glyph, "⚡", "the status glyph reflects the agent state")
        XCTAssertEqual(attentionRow.session?.browser, "chrome")
        XCTAssertEqual(attentionRow.session?.conversationId, "https://claude.ai/chat/row",
                       "the M39 identity falls back to the tab URL (pin-tab parity)")

        let cliRow = try XCTUnwrap(group.rows.last)
        XCTAssertEqual(cliRow.fullTitle, "codex — cargo test (cli)",
                       "the M72 session identity renders uniformly")
        XCTAssertEqual(cliRow.session?.conversationId, "conv-cli-1")
        XCTAssertEqual(cliRow.detail?.contains("cli") ?? false, true)
    }

    /// T1: the worktree's M72 sessions bind under the worktree, and a
    /// session no workspace claims surfaces in the honest unassigned group.
    func testWorktreeSessionsBindAndUnassignedSessionsSurface() throws {
        let alpha = project("alpha", tabs: [tab(id: 1, status: .idle)])
        let worktree = project(
            "alpha-featx", tabs: [], worktreeOf: "alpha", worktreeBranch: "feat/x"
        )
        let state = derive(
            [alpha, worktree],
            sessions: [
                cliSession(id: "cli-wt", repoPath: "/repos/alpha-featx"),
                cliSession(id: "cli-lost", repoPath: nil),
            ]
        )
        let group = try XCTUnwrap(state.groups.first { $0.repo == "alpha" })
        XCTAssertTrue(
            group.rows.contains { $0.id == "session:cli-wt" },
            "the CLI session bound to the worktree path renders under the worktree"
        )
        let unassigned = try XCTUnwrap(state.groups.first { $0.repo == "Unassigned sessions" })
        XCTAssertTrue(
            unassigned.rows.contains { $0.id == "session:cli-lost" },
            "an unbound M72 session is honestly unassigned, never dropped"
        )
    }

    /// INV-15: archived sessions (either wire form) leave the outline;
    /// blind sessions render blind, never idle.
    func testArchivedSessionsHideAndBlindSessionsSurface() throws {
        let alpha = project("alpha", tabs: [tab(id: 1, status: .idle)])
        let state = derive(
            [alpha],
            sessions: [
                cliSession(id: "cli-done", repoPath: "/repos/alpha", status: .archived),
                cliSession(id: "cli-flag", repoPath: "/repos/alpha", archived: true),
                cliSession(id: "cli-blind", repoPath: "/repos/alpha", status: .blind),
            ]
        )
        let ids = Set(state.groups.flatMap { $0.rows.map(\.id) })
        XCTAssertFalse(ids.contains("session:cli-done"))
        XCTAssertFalse(ids.contains("session:cli-flag"))
        let blind = try XCTUnwrap(state.groups.first { $0.rows.contains { $0.id == "session:cli-blind" } })
        XCTAssertTrue(
            blind.rows.contains { $0.glyph == "⚠" && $0.isAlert },
            "blind is a first-class honest state (INV-15)"
        )
    }

    // MARK: T1/T2 — filters and search

    /// T1: "filters (attention/working/ZIP/artifacts/muted)" — each chip
    /// keeps exactly the rows/groups its predicate names.
    func testEachFilterKeepsItsPredicateRows() throws {
        let working = project("working", tabs: [tab(id: 1, status: .working)])
        let idle = project("idle", tabs: [tab(id: 1, status: .idle)])
        let alert = project("alert", tabs: [tab(id: 1, title: "Needs you", status: .needsAttention)])
        let base = [working, idle, alert]

        let attention = derive(base, filters: [.attention])
        XCTAssertEqual(attention.groups.map(\.repo), ["alert"],
                       "attention keeps only alert rows (and their group header)")

        let workingOnly = derive(base, filters: [.working])
        XCTAssertEqual(workingOnly.groups.map(\.repo), ["working"])

        // Repo-level filters: ZIP and artifacts read the M132 index.
        let zipProject = project("zippy", tabs: [tab(id: 1, status: .idle)])
        let zips = derive(
            [working, zipProject],
            artifacts: [
                ArtifactSummary(id: "art-1", name: "drop.zip", repoPath: "/repos/zippy"),
                ArtifactSummary(id: "art-2", name: "patch.diff", repoPath: "/repos/zippy"),
                ArtifactSummary(id: "art-3", name: "unassigned.zip", repoPath: nil),
            ]
        )
        XCTAssertEqual(zips.groups.map(\.repo), ["working", "zippy"], "no filter — everything")
        XCTAssertEqual(zips.groups.first { $0.repo == "zippy" }?.zipCount, 1)
        XCTAssertEqual(zips.groups.first { $0.repo == "zippy" }?.artifactCount, 2,
                       "the unassigned artifact indexes under nothing")
        XCTAssertTrue(
            derive([working], filters: [.zip], artifacts: []).groups.isEmpty,
            "the ZIP filter hides repos without captured archives"
        )
        XCTAssertTrue(
            derive([working], filters: [.artifacts], artifacts: []).groups.isEmpty,
            "the artifacts filter hides repos without captured artifacts"
        )

        // Muted: the repo inside its mute window stays, others drop.
        let now: UInt64 = 1_766_000_061_000
        let muted = project("quiet", tabs: [tab(id: 1, status: .working)], mutedUntilMs: now + 1_000)
        XCTAssertEqual(
            derive([muted, working], nowMs: now, filters: [.muted]).groups.map(\.repo),
            ["quiet"],
            "the muted chip surfaces the muted repo"
        )
        XCTAssertEqual(
            derive([muted, working], nowMs: now + 2_000, filters: [.muted]).groups.isEmpty,
            true,
            "an expired window is not muted (INV-15)"
        )
    }

    /// T2: "type-to-filter" — the search matches repo names, session
    /// titles, URLs and conversation ids; the group header re-roots when a
    /// session matches.
    func testSearchFiltersAcrossTheHaystack() throws {
        let alpha = project("alpha", tabs: [tab(id: 1, title: "Refactor the feed")])
        let beta = project("beta", tabs: [tab(id: 1, title: "Ship the drop inbox")])
        let state = derive([alpha, beta], search: "drop inbox")
        XCTAssertEqual(state.groups.map(\.repo), ["beta"])
        XCTAssertTrue(state.groups[0].rows.contains { $0.kind == .repo },
                      "the header re-roots above the matching session")

        let byRepo = derive([alpha, beta], search: "alpha")
        XCTAssertEqual(byRepo.groups.map(\.repo), ["alpha"])

        let byUrl = derive([alpha], search: "claude.ai")
        XCTAssertEqual(byUrl.groups.count, 1, "URLs join the haystack")
        XCTAssertTrue(byUrl.groups[0].rows.contains { $0.kind == .session })

        let nothing = derive([alpha, beta], search: "zzz-not-there")
        XCTAssertEqual(nothing.emptyState, .noMatches, "a filtered-out view says so (INV-15)")
    }

    /// Multiple active chips intersect (AND).
    func testFiltersIntersect() {
        let now: UInt64 = 1_766_000_061_000
        let both = project(
            "both",
            tabs: [tab(id: 1, title: "Needs you", status: .needsAttention)],
            mutedUntilMs: now + 1_000,
            branchCi: BranchCiPayload(branch: "main", state: "failure")
        )
        let alertOnly = project(
            "alert-only", tabs: [tab(id: 1, title: "Needs you", status: .needsAttention)]
        )
        let state = derive(
            [both, alertOnly],
            nowMs: now,
            filters: [.attention, .muted]
        )
        XCTAssertEqual(
            state.groups.map(\.repo), ["both"],
            "attention ∧ muted keeps only the repo satisfying both"
        )
    }

    // MARK: T3/A3 — selection persistence

    /// A3: "Selection stays stable when background updates reorder rows" —
    /// the resolution keys on the stable row id, never the index.
    func testSelectionSurvivesReorderingUpdates() throws {
        let first = project("alpha", tabs: [tab(id: 1, title: "Alpha agent", status: .working)])
        let second = project("beta", tabs: [tab(id: 1, title: "Beta agent", status: .idle)])
        let initial = derive([first, second])
        let selectedId = try XCTUnwrap(initial.selectionId)
        XCTAssertTrue(selectedId.contains("alpha"), "the first row takes the initial selection")

        // A background update that reorders the projects must not move the
        // selection (the view model re-derives with the same id).
        let reordered = derive(
            [second, first], selection: selectedId
        )
        XCTAssertEqual(reordered.selectionId, selectedId, "A3: the id survives the reorder")

        // A value-identical re-derive is value-identical (INV-04: no
        // flicker — the diff has nothing to render).
        let again = derive([second, first], selection: selectedId)
        XCTAssertEqual(again, reordered, "unchanged input derives an unchanged state")
    }

    /// A3: when the selected row leaves the dashboard, the selection
    /// honestly falls to the first visible row instead of dangling.
    func testSelectionFallsBackWhenTheRowVanishes() throws {
        let alpha = project("alpha", tabs: [tab(id: 1, title: "Alpha agent", status: .working)])
        let initial = derive([alpha])
        XCTAssertEqual(initial.selectionId, "session:alpha:1:1")
        let gone = derive([project("beta", tabs: [tab(id: 1, status: .idle)])], selection: "session:alpha:1:1")
        XCTAssertEqual(gone.selectionId, "session:beta:1:1", "the fallback keeps keyboard operability")
    }

    // MARK: T2 — the detail pane + bindings

    /// T2: "Quick Look-style detail pane" — the selected row's facts and
    /// the M69 match explanation land in the detail lines.
    func testDetailPaneCarriesTheSelectedRowFacts() throws {
        let alpha = project(
            "alpha",
            tabs: [tab(id: 1, title: "Refactor the feed")],
            branch: "feat/alpha",
            favoriteEditor: "zed",
            matchDetails: [
                TabMatchDetail(
                    browser: "chrome", window_id: 1, tab_id: 1, repo: "alpha",
                    confidence: 0.9, reasons: ["cwd path contains repo name", "url host alias"]
                )
            ]
        )
        let state = derive([alpha], selection: "session:alpha:1:1")
        let detail = try XCTUnwrap(state.detail)
        XCTAssertEqual(detail.rowId, "session:alpha:1:1")
        XCTAssertEqual(detail.headline, "alpha: Refactor the feed", "the headline is untruncated")
        let labels = detail.lines.map(\.label)
        XCTAssertTrue(labels.contains("Branch"))
        XCTAssertTrue(labels.contains("Status"))
        XCTAssertTrue(labels.contains("Browser"))
        XCTAssertTrue(labels.contains("URL"))
        XCTAssertTrue(labels.contains("Conversation"))
        let match = try XCTUnwrap(detail.lines.first { $0.label == "Match" })
        XCTAssertEqual(match.value, "cwd path contains repo name; url host alias",
                       "the M69 explanation rides the pane, strongest signal first")
        let editor = try XCTUnwrap(detail.lines.first { $0.label == "Editor" })
        XCTAssertEqual(editor.value, "zed")
        let path = try XCTUnwrap(detail.lines.first { $0.label == "Path" })
        XCTAssertEqual(path.value, "/repos/alpha")
    }

    /// T2: the binding catalogue covers every key the milestone names and
    /// each reads over VoiceOver (A2).
    func testBindingCatalogueCoversTheT2KeyboardMap() {
        let keys = CockpitBinding.allCases.map(\.key)
        for binding in CockpitBinding.allCases {
            XCTAssertFalse(binding.title.isEmpty)
            XCTAssertFalse(binding.accessibilityLabel.isEmpty)
        }
        XCTAssertTrue(keys.contains("⏎"), "arrow/⏎ navigation")
        XCTAssertTrue(keys.contains("⌘O"), "editor")
        XCTAssertTrue(keys.contains("⌘T"), "terminal")
        XCTAssertTrue(keys.contains("⌘M"), "mute")
        XCTAssertTrue(keys.contains("⌘P"), "pin")
        XCTAssertTrue(keys.contains("⌘/"), "cheat sheet")
    }

    // MARK: T4 — empty and first-run states

    /// T4: "Empty states and first-run states (no repos, no extension,
    /// permissions missing)" — every state is reachable from wire facts
    /// alone (INV-15), and the adapter-blind state is the honest
    /// permissions surface the payload carries today.
    func testEmptyAndFirstRunStatesAreReachable() {
        XCTAssertEqual(
            derive([], connection: .failed("socket closed")).emptyState,
            .disconnected("socket closed"),
            "a dead session is never presented as data (INV-15)"
        )
        // M124 T1: a live connect attempt renders the loading skeletons,
        // not the disconnected headline; idle (never started / stopped)
        // and failed stay honestly disconnected with their reason.
        XCTAssertEqual(derive([], connection: .connecting).emptyState, .loading)
        XCTAssertEqual(derive([], connection: .idle).emptyState, .disconnected(nil))
        XCTAssertEqual(derive([]).emptyState, .noRepos, "first run: no repositories")
        XCTAssertEqual(
            derive([project("alpha", tabs: [])]).emptyState,
            .noSessions,
            "repos without any agent session = the no-extension state"
        )
        XCTAssertEqual(
            derive(
                [project("alpha", tabs: [
                    TabContextPayload(
                        browser: "chrome", window_id: 1, tab_id: 1,
                        url: "https://claude.ai/chat/1", title: "t", context_snippet: "",
                        status: .idle, updated_at_ms: 1,
                        adapter_health: AdapterHealth(state: .blind)
                    )
                ])]
            ).emptyState,
            .adaptersBlind,
            "every session blind = the honest capability state (INV-15)"
        )
    }

    // MARK: M124 — motion, loading skeletons and layout stability

    /// M124 A2: "No layout jumps when data updates" — a background
    /// reorder changes the rows' order, never their structure: same ids,
    /// same count, same per-row values. The views add the shared fixed
    /// slot height (`CockpitRowMetrics.rowHeight`) and animate the move
    /// at the `reorder` token, so an update is a move, not a resize.
    func testBackgroundReorderChangesOrderNeverStructure() {
        let before = derive([project("alpha", tabs: [tab(id: 1)]), project("beta", tabs: [tab(id: 2)])])
        let after = derive([project("beta", tabs: [tab(id: 2)]), project("alpha", tabs: [tab(id: 1)])])
        XCTAssertEqual(Set(before.rows.map(\.id)), Set(after.rows.map(\.id)))
        XCTAssertEqual(before.rows.count, after.rows.count)
        XCTAssertEqual(before.rows.map(\.id), after.rows.map(\.id), "the alphabetical display order keeps the row ids stable")
    }

    /// M124 A2: unchanged input keeps value-identical state, so the list
    /// idles instead of flickering (INV-04's layout face).
    func testUnchangedInputKeepsValueIdenticalState() {
        let payload = [project("alpha", tabs: [tab(id: 1)])]
        XCTAssertEqual(derive(payload), derive(payload))
    }

    /// M124 T1: the loading-skeleton geometry is the populated row's
    /// geometry — one shared constant set renders both (the row view and
    /// the skeleton view consume `CockpitRowMetrics`), so the handoff
    /// from skeletons to data cannot jump the layout (A2).
    func testSkeletonGeometryMatchesThePopulatedRowSlot() {
        XCTAssertEqual(CockpitRowMetrics.rowHeight, 34)
        XCTAssertEqual(CockpitRowMetrics.glyphWidth, 18, "the glyph column the real rows render")
        XCTAssertGreaterThan(CockpitRowMetrics.skeletonRowCount, 0)
    }

    // MARK: A2 — accessibility

    /// A2: "Full keyboard operability" — every rendered row, filter chip
    /// and state carries a non-empty VoiceOver label naming its facts.
    func testAccessibilityLabelsCoverEveryRowAndFilter() throws {
        let state = derive(
            [
                project(
                    "alpha", tabs: [tab(id: 1)], branch: "feat/alpha", dirtyFiles: 2,
                    branchCi: BranchCiPayload(branch: "feat/alpha", state: "failure"),
                    pullRequest: PrPayload(
                        number: 7, title: "t", url: "u", state: "open",
                        review_decision: "none", head_branch: "feat/alpha"
                    )
                )
            ],
            sessions: [cliSession(id: "cli-1", repoPath: "/repos/alpha")]
        )
        for row in state.rows {
            XCTAssertFalse(row.accessibilityLabel.isEmpty)
            XCTAssertTrue(row.accessibilityLabel.contains(row.title), "labels name the row")
        }
        let repoRow = try XCTUnwrap(state.rows.first { $0.kind == .repo })
        XCTAssertTrue(repoRow.accessibilityLabel.contains("CI failed"))
        XCTAssertTrue(repoRow.accessibilityLabel.contains("pull request #7"))
        for filter in CockpitFilter.allCases {
            XCTAssertFalse(filter.accessibilityLabel.isEmpty)
        }
        XCTAssertFalse(state.accessibilityLabel.isEmpty)
    }

    // MARK: INV-05 — truncation

    /// INV-05: row titles truncate at the invariant budget with the full
    /// text kept for the tooltip, detail headline and VoiceOver.
    func testRowTitlesTruncateButKeepTheFullText() throws {
        let long = "explain the race condition in the sync worker when the alarm fires"
        let alpha = project("alpha", tabs: [tab(id: 1, title: long)])
        let state = derive([alpha])
        let row = try XCTUnwrap(state.rows.first { $0.kind == .session })
        XCTAssertLessThanOrEqual(row.title.count, CockpitStateDerivation.titleLimit)
        XCTAssertTrue(row.title.hasSuffix("…"))
        XCTAssertEqual(row.fullTitle, "alpha: \(long)")
        let detail = try XCTUnwrap(state.detail)
        XCTAssertEqual(detail.headline, row.fullTitle, "the pane keeps the full text")
    }

    // MARK: A1 — the open budget at 200 sessions

    /// A1: "…remains smooth at 200 sessions (60 fps scroll)" and "shows
    /// data in < 100 ms (cached)". The open path is one synchronous
    /// derivation over the already-folded dashboard; this pins its cost
    /// at the A1 scale (50 workspaces × 4 tabs + 50 CLI sessions = 250
    /// session rows — past the 200 the criterion names). The scroll
    /// smoothness is SwiftUI's lazy list over these stable-id rows.
    func testDerivationStaysInsideTheBudgetAtTwoHundredSessions() throws {
        var loads = [Double](repeating: 0, count: 3)
        let sampled = getloadavg(&loads, 3)
        try XCTSkipIf(sampled > 0 && loads[0] > 8, "host load \(loads[0]) > 8; timing not comparable")
        var projects: [ProjectWorkspace] = []
        for repo in 0..<50 {
            projects.append(
                project(
                    "repo-\(repo)",
                    tabs: (0..<4).map { index in
                        tab(
                            id: Int64(index),
                            title: "Session \(repo)-\(index) — long enough to be realistic",
                            status: index % 2 == 0 ? .working : .idle
                        )
                    },
                    branch: "feat/repo-\(repo)",
                    dirtyFiles: 1
                )
            )
        }
        let sessions = (0..<50).map { index in
            cliSession(id: "cli-\(index)", repoPath: "/repos/repo-\(index)")
        }
        let artifacts = (0..<50).map { index in
            ArtifactSummary(id: "art-\(index)", name: "drop-\(index).zip", repoPath: "/repos/repo-\(index)")
        }
        let payload = DashboardPayload(projects: projects, sessions: sessions)
        let start = Date()
        let state = CockpitStateDerivation.derive(
            payload: payload,
            connection: .live,
            nowMs: 1_766_000_061_000,
            search: "",
            filters: [],
            selection: nil,
            artifacts: artifacts
        )
        let elapsedSeconds = Date().timeIntervalSince(start)
        XCTAssertEqual(state.rows.filter { $0.kind == .session }.count, 250)
        XCTAssertLessThan(
            elapsedSeconds, 0.1,
            "the derivation must stay inside the A1 budget; measured \(elapsedSeconds)s"
        )
    }
}
