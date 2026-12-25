// `MenuBarState.swift` — the menu bar's decision core (M92 T1/T2/T4,
// `docs/milestones/M92.md`).
//
// A pure derivation from the folded dashboard payload (`BraidClient`'s
// `DashboardUpdate`, M8) plus the honest connection state onto everything
// the `MenuBarExtra` renders: the icon state, the badge count, the menu
// content (attention queue, active workspaces, recent repos, quick-toggle
// descriptors) and the accessibility text. ADR 0020 §4: SwiftUI owns the
// declarative surface — this file owns none of it, so every rule here is
// unit-testable off-AppKit and the view stays a 1:1 projection.
//
// Invariants this module carries:
// - INV-05: menu titles are truncated (≤ 38 chars) with the full text kept
//   for the tooltip; status badges are glyphs inside the title.
// - INV-15: honest state. `paused`, `disconnected` and the agent states
//   are distinct; a muted repo's alerts leave the attention queue (the
//   user muted that repo), while its failing CI still surfaces (mute
//   silences notifications, never information).

import BraidClient
import BraidDesign
import Foundation
import SwiftUI

/// The six icon states T1 names; the derivation makes exactly one of them
/// visible at a time (precedence documented on [`MenuBarState.derive`]).
public enum MenuBarIconState: String, Equatable, Sendable, CaseIterable {
    /// Live, nothing to look at.
    case idle
    /// At least one agent is streaming.
    case working
    /// The attention queue is non-empty.
    case needsAttention
    /// An agent finished (no attention left).
    case completed
    /// The user paused ContextBraid (M91 T4 gate).
    case paused
    /// No live daemon session (INV-15: never presented as idle).
    case disconnected
}

public extension MenuBarIconState {
    /// M125 T1 (`docs/milestones/M125.md`): the primary remedy this state
    /// carries. The disconnected menu bar offers the honest reconnect (the
    /// view maps it to the view-model's restart); every other state is
    /// self-evident, so the states-catalogue link is the remedy.
    var remedy: StateRemedy {
        switch self {
        case .disconnected:
            return .reconnect
        case .idle, .working, .needsAttention, .completed, .paused:
            return .docsLinkOnly
        }
    }
}

/// The layout density (T4): compact shows the attention queue and the
/// active workspaces; detailed additionally lists the recent repos and the
/// workspace detail lines. The persistence switch belongs to the M96
/// settings window; M92 provides both layouts.
public enum MenuBarDensity: String, Equatable, Sendable, CaseIterable {
    case compact
    case detailed
}

/// One attention-queue row: an agent waiting on the user, or a branch
/// whose CI failed (M75 T3 parity — the menu bar badge reflects "CI failed
/// on feature/x").
public struct MenuBarAttentionItem: Equatable, Identifiable, Sendable {
    public enum Kind: Equatable, Sendable {
        /// A tab with `AgentStatus.needsAttention`.
        case agentAlert
        /// A workspace whose `branch_ci.state == "failure"`.
        case ciFailure
    }

    /// Stable id (`alert:<repo>:<tab>` / `ci:<repo>:<branch>`) so the menu
    /// diffing stays reference-stable across feeds (INV-04 spirit).
    public let id: String
    public let kind: Kind
    public let repo: String
    /// The truncated row title (INV-05).
    public let title: String
    /// The full text the tooltip and VoiceOver carry (INV-05, A2).
    public let fullTitle: String
    public let branch: String?

    public init(
        id: String, kind: Kind, repo: String, title: String, fullTitle: String, branch: String?
    ) {
        self.id = id
        self.kind = kind
        self.repo = repo
        self.title = title
        self.fullTitle = fullTitle
        self.branch = branch
    }
}

/// One active-workspace row: a repo that currently hosts agent tabs.
public struct MenuBarWorkspaceItem: Equatable, Identifiable, Sendable {
    public let id: String
    public let repo: String
    public let branch: String?
    /// The truncated tab title (INV-05); the detail line in detailed mode.
    public let title: String
    /// The full text for tooltip + VoiceOver (INV-05, A2).
    public let fullTitle: String
    /// The compact status glyph inside the title (INV-05: badges are
    /// glyphs, `MenuBarExtra` submenus carry no subtitle prop).
    public let glyph: String
    /// The repo's mute window is active right now.
    public let muted: Bool
    /// The checked-out branch's CI failed (M75 T3).
    public let failing: Bool

    public init(
        id: String, repo: String, branch: String?, title: String, fullTitle: String,
        glyph: String, muted: Bool, failing: Bool
    ) {
        self.id = id
        self.repo = repo
        self.branch = branch
        self.title = title
        self.fullTitle = fullTitle
        self.glyph = glyph
        self.muted = muted
        self.failing = failing
    }
}

/// One recent-repo row (detailed layout): an idle repo ordered by its last
/// commit — the quick-jump list the Raycast menu bar grouped under
/// "Repositories".
public struct MenuBarRecentRepoItem: Equatable, Identifiable, Sendable {
    public let id: String
    public let repo: String
    public let branch: String?
    /// The truncated last-commit line (INV-05).
    public let title: String
    public let fullTitle: String

    public init(
        id: String, repo: String, branch: String?, title: String, fullTitle: String
    ) {
        self.id = id
        self.repo = repo
        self.branch = branch
        self.title = title
        self.fullTitle = fullTitle
    }
}

/// The fixed menu actions T2 names; the copy is stable English until the
/// Swift i18n surface joins the M121 pipeline (tracked gap).
public enum MenuBarAction: String, CaseIterable, Sendable {
    /// Opens the cockpit window (M93).
    case openCockpit
    /// Opens the command palette window (M94).
    case openPalette
    /// Opens the settings window (the M92 scene until M96).
    case settings
    /// Flips the "Pause ContextBraid" gate (M91 T4 seam).
    case togglePause

    public var title: String {
        switch self {
        case .openCockpit: "Open Cockpit"
        case .openPalette: "Open Palette"
        case .settings: "Settings…"
        case .togglePause: "Pause ContextBraid"
        }
    }

    /// A2: every menu item reads meaningfully over VoiceOver.
    public var accessibilityLabel: String {
        switch self {
        case .openCockpit: "Open the ContextBraid cockpit window"
        case .openPalette: "Open the ContextBraid command palette"
        case .settings: "Open ContextBraid settings"
        case .togglePause: "Pause or resume ContextBraid notifications"
        }
    }
}

/// Everything one `MenuBarExtra` renders for one dashboard state.
public struct MenuBarState: Equatable, Sendable {
    public let iconState: MenuBarIconState
    /// The attention count the badge shows; `nil` hides the badge.
    public let badgeCount: Int?
    public let attentionQueue: [MenuBarAttentionItem]
    public let workspaces: [MenuBarWorkspaceItem]
    /// Empty in the compact layout (T4).
    public let recentRepos: [MenuBarRecentRepoItem]
    /// The daemon's pause gate (M91 T4), read back through `config.get`.
    public let paused: Bool
    /// The working/completed agent counts the tooltip quotes.
    public let workingCount: Int
    public let completedCount: Int
    /// The layout density the state was derived for (T4).
    public let density: MenuBarDensity
    /// The icon sentence VoiceOver reads for the status item (A2).
    public let accessibilityLabel: String
    /// The item-level tooltip (the per-row tooltips are the items' full titles).
    public let tooltip: String

    /// The per-workspace mute action copy the menu renders (T2 quick
    /// toggles): arm 8 h, or clear when already muted.
    public static func muteActionTitle(muted: Bool) -> String {
        muted ? "Clear Mute" : "Mute for 8 Hours"
    }

    /// The pause action title reflects the honest state (INV-15).
    public static func pauseActionTitle(paused: Bool) -> String {
        paused ? "Resume ContextBraid" : MenuBarAction.togglePause.title
    }
}

/// The M92 derivation entry point. Precedence (documented so the menu bar
/// never guesses silently, INV-15):
/// 1. No live session (`failed` / `connecting` / `idle`) → `.disconnected`.
/// 2. The daemon's pause gate → `.paused` (the product is paused; agent
///    states stay visible in the menu, not in the icon).
/// 3. Non-empty attention queue → `.needsAttention`.
/// 4. Any working agent → `.working`.
/// 5. Any completed agent → `.completed`.
/// 6. Otherwise → `.idle`.
public enum MenuBarStateDerivation {
    /// The INV-05 menu-title budget.
    public static let menuTitleLimit = 38
    /// The recent-repo cap (the quick-jump list stays scannable).
    public static let recentRepoLimit = 5

    /// INV-05: titles beyond 38 characters are cut on a character
    /// boundary with an ellipsis; the caller keeps the full text for the
    /// tooltip.
    public static func truncateForMenuBar(_ text: String) -> String {
        guard text.count > menuTitleLimit else { return text }
        let cut = text.prefix(menuTitleLimit - 1)
        return "\(cut)…"
    }

    /// Derives the state the menu bar renders.
    ///
    /// - Parameters:
    ///   - payload: the folded dashboard state (`DashboardUpdate.payload`).
    ///   - connection: the honest connection lifecycle of the client.
    ///   - paused: the daemon's pause gate (from `config.get`, not local).
    ///   - nowMs: epoch-ms the mute windows are evaluated against (injected
    ///     so tests are deterministic — M24's no-real-clock rule).
    ///   - density: compact or detailed layout (T4).
    public static func derive(
        payload: DashboardPayload,
        connection: ConnectionState,
        paused: Bool,
        nowMs: UInt64,
        density: MenuBarDensity
    ) -> MenuBarState {
        let live: Bool
        switch connection {
        case .live, .degraded:
            live = true
        case .idle, .connecting, .failed:
            live = false
        }

        var attention: [MenuBarAttentionItem] = []
        var workspaceItems: [MenuBarWorkspaceItem] = []
        var working = 0
        var completed = 0

        for project in payload.projects {
            let muted = (project.muted_until_ms ?? 0) > nowMs
            let failing = (project.branch_ci?.state ?? "") == "failure"
            for tab in project.tabs {
                switch tab.status {
                case .working:
                    working += 1
                case .completed:
                    completed += 1
                case .needsAttention:
                    // INV-15 + the mute contract: a muted repo's alerts
                    // leave the queue (the user silenced that repo).
                    if !muted {
                        let full = "\(project.repo_name): \(tab.title)"
                        attention.append(
                            MenuBarAttentionItem(
                                id: "alert:\(project.repo_name):\(tab.tab_id)",
                                kind: .agentAlert,
                                repo: project.repo_name,
                                title: truncateForMenuBar(tab.title),
                                fullTitle: full,
                                branch: project.git_branch
                            )
                        )
                    }
                case .idle:
                    break
                }
            }
            if failing {
                let branch = project.branch_ci?.branch ?? project.git_branch ?? "unknown"
                let full = "CI failed on \(branch) — \(project.repo_name)"
                attention.append(
                    MenuBarAttentionItem(
                        id: "ci:\(project.repo_name):\(branch)",
                        kind: .ciFailure,
                        repo: project.repo_name,
                        title: truncateForMenuBar("CI failed on \(branch)"),
                        fullTitle: full,
                        branch: branch
                    )
                )
            }
            if let first = project.tabs.first {
                let glyph = failing ? "✗" : (muted ? "~" : glyph(for: first.status))
                workspaceItems.append(
                    MenuBarWorkspaceItem(
                        id: project.repo_name,
                        repo: project.repo_name,
                        branch: project.git_branch,
                        title: truncateForMenuBar(first.title),
                        fullTitle: "\(project.repo_name): \(first.title)",
                        glyph: glyph,
                        muted: muted,
                        failing: failing
                    )
                )
            }
        }

        attention.sort { ($0.repo, $0.id) < ($1.repo, $1.id) }
        workspaceItems.sort { $0.repo < $1.repo }

        // Recent repos: idle repos ordered by their last commit (the
        // complement of the active-workspace rows), detailed layout only.
        var recent: [MenuBarRecentRepoItem] = []
        if density == .detailed {
            let activeIds = Set(workspaceItems.map(\.id))
            recent = payload.projects
                .filter { !activeIds.contains($0.repo_name) && $0.last_commit_ts != nil }
                .sorted { ($0.last_commit_ts ?? 0) > ($1.last_commit_ts ?? 0) }
                .prefix(recentRepoLimit)
                .map { project in
                    let commit = project.last_commit_msg ?? "(no commit message)"
                    return MenuBarRecentRepoItem(
                        id: project.repo_name,
                        repo: project.repo_name,
                        branch: project.git_branch,
                        title: truncateForMenuBar(commit),
                        fullTitle: "\(project.repo_name) — \(commit)"
                    )
                }
        }

        let iconState: MenuBarIconState
        if !live {
            iconState = .disconnected
        } else if paused {
            iconState = .paused
        } else if !attention.isEmpty {
            iconState = .needsAttention
        } else if working > 0 {
            iconState = .working
        } else if completed > 0 {
            iconState = .completed
        } else {
            iconState = .idle
        }

        let badge = attention.isEmpty ? nil : attention.count
        let label = accessibilityLabel(
            iconState: iconState, attention: attention.count, working: working,
            completed: completed, workspaces: workspaceItems.count
        )
        let tooltip = tooltipText(
            iconState: iconState, attention: attention.count, working: working,
            completed: completed, workspaces: workspaceItems.count
        )

        return MenuBarState(
            iconState: iconState,
            badgeCount: badge,
            attentionQueue: attention,
            workspaces: workspaceItems,
            recentRepos: recent,
            paused: paused,
            workingCount: working,
            completedCount: completed,
            density: density,
            accessibilityLabel: label,
            tooltip: tooltip
        )
    }

    /// The compact status glyph inside a workspace title (INV-05: badges
    /// are glyphs; no subtitle prop).
    static func glyph(for status: AgentStatus) -> String {
        switch status {
        case .needsAttention: "⚡"
        case .working: "●"
        case .completed: "✓"
        case .idle: "~"
        }
    }

    /// A2: the status item always reads a meaningful sentence.
    static func accessibilityLabel(
        iconState: MenuBarIconState, attention: Int, working: Int, completed: Int,
        workspaces: Int
    ) -> String {
        switch iconState {
        case .needsAttention:
            return "ContextBraid, \(attention) \(attention == 1 ? "agent needs" : "agents need") attention"
        case .working:
            return "ContextBraid, \(working) \(working == 1 ? "agent is" : "agents are") working"
        case .completed:
            return "ContextBraid, \(completed) \(completed == 1 ? "agent" : "agents") completed"
        case .paused:
            return "ContextBraid, notifications paused"
        case .disconnected:
            return "ContextBraid, disconnected from the daemon"
        case .idle:
            return "ContextBraid, idle, \(workspaces) tracked \(workspaces == 1 ? "workspace" : "workspaces")"
        }
    }

    /// The item-level tooltip: the same sentence plus the counts.
    static func tooltipText(
        iconState: MenuBarIconState, attention: Int, working: Int, completed: Int,
        workspaces: Int
    ) -> String {
        let counts =
            "attention \(attention), working \(working), completed \(completed), workspaces \(workspaces)"
        return "\(accessibilityLabel(iconState: iconState, attention: attention, working: working, completed: completed, workspaces: workspaces)) — \(counts)"
    }
}

/// The status-icon appearance (M123 T2: the glyph and tint come from the
/// generated `BraidDesign.menuBarGlyphs` table — `design/tokens.json` —
/// so the native menu bar, Raycast, the widgets and the app rows render
/// one vocabulary, A2): SF Symbols render hierarchically so every
/// menu-bar appearance (dark, light, tinted, auto-hide layouts) keeps
/// reading; the tint carries the semantic state (the tokens' attention
/// coral for alerts, working cyan for live activity).
public extension MenuBarIconState {
    /// The SF Symbol the status item renders (the generated table's shape;
    /// the enum's `String` raw value is the table key).
    var symbolName: String {
        BraidDesign.menuBarGlyph(forKey: rawValue).symbol
    }

    /// The hierarchical tint of the symbol (INV-15: the icon is honest at
    /// a glance — coral demands attention, cyan means live activity).
    var tint: Color {
        BraidDesign.menuBarGlyph(forKey: rawValue).color
    }
}
