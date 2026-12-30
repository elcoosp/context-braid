// `MenuBarStateTests.swift` — the M92 acceptance criteria pinned as tests
// (`docs/milestones/M92.md`). Each test quotes the criterion it verifies:
//
// > **A1.** State change → icon update p95 < 100 ms; idle CPU < 0.2 %.
// > **A2.** VoiceOver reads every item with meaningful labels.
//
// plus the T1 icon-state set, the T2 menu content and the T4 layouts —
// and INV-05's truncation rule. The derivation is the pure core, so all
// of this runs off-AppKit with an injected clock (M24's fake rule).

import BraidClient
import XCTest

@testable import BraidUI

/// Builds one project with `count` tabs of the given status; `alert`
/// flips the first tab to `needsAttention` (INV-15's honest alert).
private func project(
    _ name: String,
    tabs count: Int,
    status: AgentStatus,
    branch: String? = nil,
    alert: Bool = false,
    mutedUntilMs: UInt64? = nil,
    branchCi: BranchCiPayload? = nil,
    lastCommitMsg: String? = nil,
    lastCommitTs: Int64? = nil
) -> ProjectWorkspace {
    var payload = ProjectWorkspace(
        repo_name: name,
        repo_path: "/repos/\(name)",
        tabs: (0..<count).map { index in
            TabContextPayload(
                browser: "chrome",
                window_id: 1,
                tab_id: Int64(index),
                url: "https://example.agent/chat/\(name)/\(index)",
                title: "Working on \(name) tab \(index)",
                context_snippet: "",
                status: status,
                updated_at_ms: 1
            )
        },
        has_alert: alert,
        git_branch: branch,
        last_commit_msg: lastCommitMsg,
        last_commit_ts: lastCommitTs,
        muted_until_ms: mutedUntilMs,
        branch_ci: branchCi
    )
    if alert, !payload.tabs.isEmpty {
        payload.tabs[0].status = .needsAttention
    }
    return payload
}

private func derive(
    _ projects: [ProjectWorkspace],
    connection: ConnectionState = .live,
    paused: Bool = false,
    nowMs: UInt64 = 1_766_000_000_000,
    density: MenuBarDensity = .compact
) -> MenuBarState {
    MenuBarStateDerivation.derive(
        payload: DashboardPayload(projects: projects, sessions: nil),
        connection: connection,
        paused: paused,
        nowMs: nowMs,
        density: density
    )
}

final class MenuBarStateTests: XCTestCase {
    // MARK: T1 — the six icon states

    /// T1: every icon state T1 names is reachable, with the documented
    /// precedence (disconnected > paused > attention > working > completed
    /// > idle).
    func testAllSixIconStatesAreReachable() {
        XCTAssertEqual(
            derive([]).iconState, .idle,
            "an empty live dashboard is idle"
        )
        XCTAssertEqual(
            derive([project("a", tabs: 1, status: .working)]).iconState, .working
        )
        XCTAssertEqual(
            derive([project("a", tabs: 1, status: .idle, alert: true)]).iconState,
            .needsAttention
        )
        XCTAssertEqual(
            derive([project("a", tabs: 1, status: .completed)]).iconState, .completed
        )
        XCTAssertEqual(
            derive([], paused: true).iconState, .paused,
            "the pause gate wins over agent states (INV-15)"
        )
        XCTAssertEqual(
            derive([project("a", tabs: 1, status: .working)], connection: .failed("socket closed"))
                .iconState,
            .disconnected,
            "a dead session is never presented as idle (INV-15)"
        )
        XCTAssertEqual(
            derive([project("a", tabs: 1, status: .needsAttention)], connection: .connecting)
                .iconState,
            .disconnected,
            "connecting is honest too"
        )
        // Precedence: attention beats working beats completed.
        let mixed = derive([
            project("a", tabs: 2, status: .working),
            project("b", tabs: 1, status: .completed),
            project("c", tabs: 1, status: .idle, alert: true),
        ])
        XCTAssertEqual(mixed.iconState, .needsAttention)
        XCTAssertEqual(
            derive([
                project("a", tabs: 2, status: .working),
                project("b", tabs: 1, status: .completed),
            ])
            .iconState,
            .working
        )
    }

    /// T1: the badge shows the attention count; nil hides it.
    func testBadgeCountsTheAttentionQueue() {
        let state = derive([
            project("a", tabs: 2, status: .idle, alert: true),
            project("b", tabs: 1, status: .idle, alert: true),
        ])
        XCTAssertEqual(state.badgeCount, 2)
        XCTAssertEqual(state.attentionQueue.count, 2)
        XCTAssertNil(derive([]).badgeCount, "no attention — no badge")
    }

    /// M75 T3 parity: a failing branch CI joins the attention queue even
    /// with zero agent alerts.
    func testFailingBranchCIFailsIntoTheAttentionQueue() throws {
        let state = derive([
            project(
                "alpha", tabs: 1, status: .working, branch: "feature/x",
                branchCi: BranchCiPayload(branch: "feature/x", state: "failure")
            ),
        ])
        XCTAssertEqual(state.iconState, .needsAttention)
        XCTAssertEqual(state.badgeCount, 1)
        let item = try XCTUnwrap(state.attentionQueue.first)
        XCTAssertEqual(item.kind, .ciFailure)
        XCTAssertEqual(item.branch, "feature/x")
        XCTAssertTrue(item.fullTitle.contains("CI failed on feature/x"))
    }

    /// The mute contract: a muted repo's agent alerts leave the queue, its
    /// CI failure still surfaces (mute silences notifications, never
    /// information), and the workspace row carries the muted marker.
    func testMutedRepoAlertsLeaveTheQueueButCISurfaces() {
        let now: UInt64 = 1_766_000_000_000
        let muted = derive(
            [
                project(
                    "quiet", tabs: 1, status: .idle, alert: true,
                    mutedUntilMs: now + 1_000
                ),
            ],
            nowMs: now
        )
        XCTAssertEqual(muted.iconState, .idle, "a muted alert is not attention")
        XCTAssertNil(muted.badgeCount)
        XCTAssertEqual(muted.workspaces.first?.muted, true)

        let expired = derive(
            [
                project(
                    "quiet", tabs: 1, status: .idle, alert: true,
                    mutedUntilMs: now - 1_000
                ),
            ],
            nowMs: now
        )
        XCTAssertEqual(expired.iconState, .needsAttention, "an expired window unmutes")

        let ciMuted = derive(
            [
                project(
                    "quiet", tabs: 1, status: .working, mutedUntilMs: now + 1_000,
                    branchCi: BranchCiPayload(branch: "main", state: "failure")
                ),
            ],
            nowMs: now
        )
        XCTAssertEqual(ciMuted.iconState, .needsAttention, "CI surfaces through mutes")
    }

    // MARK: T2 — menu content

    /// T2: the menu carries the attention queue, the active workspaces and
    /// the quick-toggle descriptors ("Open cockpit", "Settings…", pause).
    func testMenuContentCoversTheT2List() {
        let state = derive([
            project("alpha", tabs: 1, status: .working, branch: "feat/alpha"),
            project("beta", tabs: 1, status: .idle, alert: true),
        ])
        // Attention queue (beta's alert).
        XCTAssertEqual(state.attentionQueue.map(\.repo), ["beta"])
        // Active workspaces with branch + glyph.
        XCTAssertEqual(state.workspaces.map(\.repo), ["alpha", "beta"])
        XCTAssertEqual(state.workspaces[0].branch, "feat/alpha")
        XCTAssertEqual(state.workspaces[0].glyph, "●")
        // The fixed actions every menu renders.
        let actions = MenuBarAction.allCases.map(\.title)
        XCTAssertTrue(actions.contains(MenuBarAction.openCockpit.title))
        XCTAssertTrue(actions.contains(MenuBarAction.settings.title))
        XCTAssertTrue(actions.contains(MenuBarAction.togglePause.title))
        // The pause toggle copy reflects the honest state.
        XCTAssertEqual(MenuBarState.pauseActionTitle(paused: false), "Pause ContextBraid")
        XCTAssertEqual(MenuBarState.pauseActionTitle(paused: true), "Resume ContextBraid")
        // The mute toggle copy flips with the row state.
        XCTAssertEqual(MenuBarState.muteActionTitle(muted: false), "Mute for 8 Hours")
        XCTAssertEqual(MenuBarState.muteActionTitle(muted: true), "Clear Mute")
    }

    /// T2: recent repos are idle repos ordered by last commit, capped at
    /// five.
    func testRecentReposOrderByLastCommitAndCap() {
        var projects = [project("active", tabs: 1, status: .working)]
        for index in 0..<7 {
            projects.append(
                project(
                    "idle-\(index)", tabs: 0, status: .idle,
                    lastCommitMsg: "commit \(index)",
                    lastCommitTs: 1_000 + Int64(index)
                )
            )
        }
        let state = derive(projects, density: .detailed)
        XCTAssertEqual(state.recentRepos.count, MenuBarStateDerivation.recentRepoLimit)
        XCTAssertEqual(state.recentRepos.first?.repo, "idle-6", "newest commit first")
        XCTAssertEqual(state.recentRepos.first?.fullTitle, "idle-6 — commit 6")
        XCTAssertFalse(
            state.recentRepos.contains { $0.repo == "active" },
            "an active workspace is not a recent-repo row"
        )
        // The compact layout omits the section entirely (T4).
        XCTAssertTrue(derive(projects, density: .compact).recentRepos.isEmpty)
    }

    // MARK: T4 — layouts

    /// T4: the detailed layout adds the recent-repo section; the compact
    /// one stays lean. Both carry the attention queue and workspaces.
    func testCompactAndDetailedLayouts() {
        let projects = [
            project("alpha", tabs: 1, status: .working),
            project("idle", tabs: 0, status: .idle, lastCommitMsg: "chore: tidy", lastCommitTs: 42),
        ]
        let compact = derive(projects, density: .compact)
        let detailed = derive(projects, density: .detailed)
        XCTAssertEqual(compact.density, .compact)
        XCTAssertTrue(compact.recentRepos.isEmpty)
        XCTAssertEqual(detailed.recentRepos.map(\.repo), ["idle"])
        XCTAssertEqual(compact.workspaces.count, detailed.workspaces.count)
    }

    // MARK: A2 — accessibility

    /// A2: "VoiceOver reads every item with meaningful labels" — the
    /// status item across all six icon states, and every row label are
    /// non-empty and name the product.
    func testAccessibilityLabelsCoverEveryStateAndRow() {
        for iconState in MenuBarIconState.allCases {
            let state: MenuBarState
            switch iconState {
            case .idle:
                state = derive([])
            case .working:
                state = derive([project("a", tabs: 1, status: .working)])
            case .needsAttention:
                state = derive([project("a", tabs: 1, status: .idle, alert: true)])
            case .completed:
                state = derive([project("a", tabs: 1, status: .completed)])
            case .paused:
                state = derive([], paused: true)
            case .disconnected:
                state = derive([], connection: .failed("down"))
            }
            XCTAssertEqual(state.iconState, iconState)
            XCTAssertFalse(state.accessibilityLabel.isEmpty)
            XCTAssertTrue(
                state.accessibilityLabel.hasPrefix("ContextBraid"),
                "the label names the product: \(state.accessibilityLabel)"
            )
            XCTAssertFalse(state.tooltip.isEmpty)
        }
        let populated = derive([
            project("alpha", tabs: 1, status: .working),
            project("beta", tabs: 1, status: .idle, alert: true),
        ], density: .detailed)
        for item in populated.attentionQueue {
            XCTAssertFalse(item.fullTitle.isEmpty, "attention rows read their full text")
        }
        for item in populated.workspaces {
            XCTAssertFalse(item.fullTitle.isEmpty, "workspace rows read their full text")
        }
        for item in populated.recentRepos {
            XCTAssertFalse(item.fullTitle.isEmpty, "recent rows read their full text")
        }
        for action in MenuBarAction.allCases {
            XCTAssertFalse(action.accessibilityLabel.isEmpty)
        }
    }

    // MARK: INV-05 — truncation

    /// INV-05: "Menu bar titles are truncated (≤ 38 chars) with full text
    /// in tooltips" — a long Google-AI-style query never stretches the
    /// menu bar.
    func testMenuTitlesTruncateToTheInvariantBudget() throws {
        let long =
            "explain the race condition in the sync worker when the alarm fires during a streaming turn"
        let state = derive([project("alpha", tabs: 1, status: .idle, alert: true)])
        let truncated = MenuBarStateDerivation.truncateForMenuBar(long)
        XCTAssertLessThanOrEqual(truncated.count, MenuBarStateDerivation.menuTitleLimit)
        XCTAssertTrue(truncated.hasSuffix("…"), "the cut marks the ellipsis")
        XCTAssertEqual(
            MenuBarStateDerivation.truncateForMenuBar("short"),
            "short",
            "short titles pass through unchanged"
        )
        // The pinned item carries both forms (title for the row, full text
        // for the tooltip).
        let item = try XCTUnwrap(state.attentionQueue.first)
        XCTAssertLessThanOrEqual(item.title.count, MenuBarStateDerivation.menuTitleLimit)
        XCTAssertEqual(item.fullTitle, "alpha: Working on alpha tab 0")
    }

    // MARK: A1 — the icon-update budget

    /// A1: "State change → icon update p95 < 100 ms". The update path is
    /// one synchronous derivation call; this pins its cost over a
    /// full-scale dashboard (50 workspaces × 20 tabs = 1000 tabs) —
    /// AppKit's status re-render rides the same main-actor turn.
    func testDerivationStaysInsideTheHundredMillisecondBudget() {
        let projects = (0..<50).map { repo in
            project(
                "repo-\(repo)", tabs: 20, status: repo % 2 == 0 ? .working : .idle,
                alert: repo == 7
            )
        }
        let payload = DashboardPayload(projects: projects, sessions: nil)
        let start = Date()
        _ = MenuBarStateDerivation.derive(
            payload: payload,
            connection: .live,
            paused: false,
            nowMs: 1_766_000_000_000,
            density: .detailed
        )
        let elapsedSeconds = Date().timeIntervalSince(start)
        XCTAssertLessThan(
            elapsedSeconds, 0.1,
            "the derivation must stay inside the A1 budget; measured \(elapsedSeconds)s"
        )
    }
}
