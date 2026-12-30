// `CockpitState.swift` — the cockpit's decision core (M93 T1–T4,
// `docs/milestones/M93.md`).
//
// A pure derivation from the folded dashboard payload (M8) plus the
// M132 artifact catalogue read onto everything the cockpit window
// renders: the grouped repo → worktree → sessions outline with status
// glyphs, branch, dirty count, CI/PR badges and last activity (T1), the
// filter/search predicates (T1/T2), the stable-selection resolution (T3
// A3), the Quick Look-style detail lines and the empty/first-run states
// (T4). ADR 0020 §4: SwiftUI owns the declarative surface — this file
// owns none of it, so every rule here is unit-testable off-AppKit and
// the view stays a 1:1 projection (the `MenuBarState` precedent, M92).
//
// Invariants this module carries:
// - INV-04 (client twin): unchanged input keeps value-identical rows so
//   the SwiftUI list idles instead of flickering (T3 diffed updates).
// - INV-05: row titles are truncated (≤ 38 chars) with the full text
//   kept for the tooltip and VoiceOver.
// - INV-15: every state is honest — `disconnected` while no session is
//   live, blind adapters surface as blind, a filtered-out view says so.

import BraidClient
import CoreGraphics
import Foundation

/// The T1 filter chips: attention/working/ZIP/artifacts/muted. Multiple
/// active filters intersect (AND); an empty set shows everything.
public enum CockpitFilter: String, CaseIterable, Sendable, Equatable {
    /// Rows where an agent waits on the user, or branch CI failed (M75 T3).
    case attention
    /// Rows with at least one working agent session.
    case working
    /// Repos whose M131 catalogue holds captured `.zip` archives (the
    /// Drop Inbox / extension auto-download products).
    case zip
    /// Repos with any captured artifact (M132 catalogue read).
    case artifacts
    /// Repos inside an active mute window (M0 mute semantics).
    case muted

    /// The chip copy (stable English until the Swift i18n surface joins
    /// the M121 pipeline — the M92 deviation precedent).
    public var title: String {
        switch self {
        case .attention: "Attention"
        case .working: "Working"
        case .zip: "ZIP"
        case .artifacts: "Artifacts"
        case .muted: "Muted"
        }
    }

    /// A2: every chip reads meaningfully over VoiceOver.
    public var accessibilityLabel: String {
        switch self {
        case .attention: "Show only rows that need attention"
        case .working: "Show only rows with working agents"
        case .zip: "Show only repositories with captured ZIP archives"
        case .artifacts: "Show only repositories with captured artifacts"
        case .muted: "Show only muted repositories"
        }
    }
}

/// The T4 empty/first-run states; the view renders one at a time and the
/// derivation picks it from wire facts only (INV-15 — never a guess).
public enum CockpitEmptyState: Equatable, Sendable {
    /// No live daemon session; carries the failure reason when known.
    case disconnected(String?)
    /// A session is opening but no dashboard has arrived yet — the M124
    /// T1 loading-skeleton presentation (the honest "the answer is
    /// coming" state; never a spinner, never the disconnected headline
    /// while the session is mid-open).
    case loading
    /// Live, but the dashboard carries no repositories at all (first run).
    case noRepos
    /// Repos exist, but zero agent sessions anywhere (no extension
    /// reporting, no CLI agents detected).
    case noSessions
    /// Every present session is adapter-blind (M37): the extension cannot
    /// read the pages it matched — an honest capability state, never
    /// presented as idle (INV-15).
    case adaptersBlind
    /// Live filters/search hide every row of an otherwise populated
    /// dashboard.
    case noMatches
    /// The cockpit has data to render.
    case populated
}

public extension CockpitEmptyState {
    /// M125 T1 (`docs/milestones/M125.md`): the primary remedy this state
    /// carries — "design and implement each with illustration, text,
    /// primary action, and link to docs". The cockpit view maps
    /// `.reconnect`/`.copyReposAdd`/`.clearSearchAndFilters` to the real
    /// view-model calls and renders the states-catalogue link under every
    /// state (A2: no dead end, never a blank area).
    var remedy: StateRemedy {
        switch self {
        case .disconnected:
            return .reconnect
        case .loading:
            // The honest "the answer is coming" state needs no user
            // action — the docs link is the remedy.
            return .docsLinkOnly
        case .noRepos:
            return .copyReposAdd
        case .noSessions:
            // Sessions appear when an agent reports; the in-cockpit fix
            // is the extension/CLI setup the detail text walks through.
            return .docsLinkOnly
        case .adaptersBlind:
            // The fix lives in the browser's tabs, not in the cockpit.
            return .docsLinkOnly
        case .noMatches:
            return .clearSearchAndFilters
        case .populated:
            return .docsLinkOnly
        }
    }
}

/// The per-repo artifact counts the ZIP/artifacts filters and the detail
/// pane read (T1). Built from the M132 `artifact.list` page.
public struct CockpitArtifactIndex: Equatable, Sendable {
    /// Captured artifacts per repository path (`location.repo`).
    public let artifactCountByRepo: [String: Int]
    /// Captured `.zip` archives per repository path.
    public let zipCountByRepo: [String: Int]

    /// Indexes one catalogue page; unassigned artifacts (no
    /// `location.repo`, M131 A2) index under nothing — they stay visible
    /// through the M72 sessions they belong to instead of guessing a repo.
    public static func index(_ artifacts: [ArtifactSummary]) -> CockpitArtifactIndex {
        var all: [String: Int] = [:]
        var zips: [String: Int] = [:]
        for artifact in artifacts {
            guard let repo = artifact.repoPath else { continue }
            all[repo, default: 0] += 1
            if artifact.name.hasSuffix(".zip") {
                zips[repo, default: 0] += 1
            }
        }
        return CockpitArtifactIndex(artifactCountByRepo: all, zipCountByRepo: zips)
    }

    public init(artifactCountByRepo: [String: Int], zipCountByRepo: [String: Int]) {
        self.artifactCountByRepo = artifactCountByRepo
        self.zipCountByRepo = zipCountByRepo
    }
}

/// What the keyboard outline is one row of (T1's grouping depth).
public enum CockpitRowKind: Equatable, Sendable {
    /// A repository (the main checkout) — the group header row.
    case repo
    /// A linked worktree of the group's repository (M68).
    case worktree
    /// One agent session: a browser tab (M34+), an editor companion (M58)
    /// or a CLI run (M72 session identity riding the dashboard).
    case session
}

/// The addressing facts one session row carries so the T2 keyboard
/// actions ride the real seams: ⏎/⌘T need the tab or terminal address,
/// ⌘P needs the M39 conversation identity (`pin-tab` parity: the
/// conversation id when the reporter published one, the tab URL fallback
/// otherwise).
public struct CockpitSessionEvidence: Equatable, Sendable {
    /// `tab.focus` address facts (web/editor sessions): the browser,
    /// window and tab ids.
    public let browser: String?
    public let profileId: String?
    public let windowId: Int64?
    public let tabId: Int64?
    /// `terminal.focus` address facts (M57): the controlling tty, the
    /// process id or the SSH-forwarded remote host (M209).
    public let tty: String?
    public let pid: UInt32?
    public let remoteHost: String?
    /// The M39 conversation identity (id or URL fallback).
    public let conversationId: String
    /// The pin platform (`learning.correct`'s reporting platform id).
    public let platform: String
    /// The source URL, when the session rides a tab.
    public let url: String?
    /// The honest status word the row and detail render (INV-15).
    public let statusText: String
    /// The M69 match explanation ("Why is this here?"), strongest signal
    /// first (A2 of the matching engine, surfaced by the detail pane).
    public let matchReasons: [String]

    public init(
        browser: String? = nil, profileId: String? = nil, windowId: Int64? = nil,
        tabId: Int64? = nil, tty: String? = nil, pid: UInt32? = nil,
        remoteHost: String? = nil, conversationId: String, platform: String,
        url: String? = nil, statusText: String, matchReasons: [String] = []
    ) {
        self.browser = browser
        self.profileId = profileId
        self.windowId = windowId
        self.tabId = tabId
        self.tty = tty
        self.pid = pid
        self.remoteHost = remoteHost
        self.conversationId = conversationId
        self.platform = platform
        self.url = url
        self.statusText = statusText
        self.matchReasons = matchReasons
    }
}

/// One outline row. Repo rows carry the group badges; session rows carry
/// their session evidence; worktree rows bridge the two. `id` is stable
/// across feeds (INV-04 spirit — reference-stable diffing, A3 selection).
public struct CockpitRow: Identifiable, Equatable, Sendable {
    /// `repo:<name>` / `worktree:<path>` / `session:<repo>:<tab|id>`.
    public let id: String
    public let kind: CockpitRowKind
    /// The truncated row title (INV-05).
    public let title: String
    /// The full text the tooltip and VoiceOver carry (INV-05, A2).
    public let fullTitle: String
    /// The compact status glyph (the menu-bar vocabulary, INV-05).
    public let glyph: String
    /// True when the glyph is an alert the user must look at (coral tint).
    public let isAlert: Bool
    /// The visible status word the row renders next to the title — the
    /// text half of M120 T2's non-color indicator (shape + text): the
    /// status never rides the glyph tint alone. nil on repo/worktree
    /// rows, whose badges already carry the words ("CI ✗", "muted").
    public let statusWord: String?
    public let branch: String?
    /// The subtitle line: dirty count, last activity or the session kind.
    public let detail: String?
    public let muted: Bool
    /// The checked-out branch's CI failed (M75 T3 badge).
    public let failing: Bool
    /// The open-PR badge copy ("#12"), when the forge reports one (M76).
    public let prBadge: String?
    /// The last activity the row renders (epoch ms), when known.
    public let lastActivityMs: UInt64?
    /// The session facts (nil on repo/worktree rows).
    public let session: CockpitSessionEvidence?

    public init(
        id: String, kind: CockpitRowKind, title: String, fullTitle: String,
        glyph: String, isAlert: Bool, statusWord: String? = nil,
        branch: String? = nil, detail: String? = nil,
        muted: Bool = false, failing: Bool = false, prBadge: String? = nil,
        lastActivityMs: UInt64? = nil, session: CockpitSessionEvidence? = nil
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.fullTitle = fullTitle
        self.glyph = glyph
        self.isAlert = isAlert
        self.statusWord = statusWord
        self.branch = branch
        self.detail = detail
        self.muted = muted
        self.failing = failing
        self.prBadge = prBadge
        self.lastActivityMs = lastActivityMs
        self.session = session
    }

    /// A2: the label VoiceOver reads for the row.
    public var accessibilityLabel: String {
        switch kind {
        case .repo:
            let base = "Repository \(fullTitle)"
            let badges = [
                failing ? "CI failed" : nil,
                prBadge.map { "pull request \($0)" } ?? nil,
                muted ? "muted" : nil,
            ].compactMap { $0 }
            return badges.isEmpty ? base : "\(base), \(badges.joined(separator: ", "))"
        case .worktree:
            return "Worktree \(fullTitle)"
        case .session:
            return "Session \(fullTitle), \(session?.statusText ?? "unknown")"
        }
    }
}

/// One repository group: the T1 outline's middle layer. `rows` carries
/// the display order — the repo header, the worktree rows (each followed
/// by its sessions), then the main checkout's sessions (tabs, then CLI
/// sessions bound by repo path).
public struct CockpitRepoGroup: Identifiable, Equatable, Sendable {
    public let id: String
    public let repo: String
    public let path: String
    public let branch: String?
    public let dirtyCount: Int?
    public let failing: Bool
    public let prBadge: String?
    public let muted: Bool
    public let artifactCount: Int
    public let zipCount: Int
    public let favoriteEditor: String?
    public let lastActivityMs: UInt64?
    public let rows: [CockpitRow]

    public init(
        id: String, repo: String, path: String, branch: String?, dirtyCount: Int?,
        failing: Bool, prBadge: String?, muted: Bool, artifactCount: Int, zipCount: Int,
        favoriteEditor: String?, lastActivityMs: UInt64?, rows: [CockpitRow]
    ) {
        self.id = id
        self.repo = repo
        self.path = path
        self.branch = branch
        self.dirtyCount = dirtyCount
        self.failing = failing
        self.prBadge = prBadge
        self.muted = muted
        self.artifactCount = artifactCount
        self.zipCount = zipCount
        self.favoriteEditor = favoriteEditor
        self.lastActivityMs = lastActivityMs
        self.rows = rows
    }
}

/// One Quick Look-style detail line (T2's detail pane).
public struct CockpitDetailLine: Equatable, Sendable {
    public let label: String
    public let value: String

    public init(label: String, value: String) {
        self.label = label
        self.value = value
    }
}

/// The Quick Look-style detail content for the selected row (T2): the
/// same facts the row carries, plus the M69 match explanation ("Why is
/// this here?") and the repo's artifact badges.
public struct CockpitDetail: Equatable, Sendable {
    /// The selected row's id (the pane renders what selection resolves).
    public let rowId: String
    /// The untruncated headline (INV-05's full text).
    public let headline: String
    public let lines: [CockpitDetailLine]

    public init(rowId: String, headline: String, lines: [CockpitDetailLine]) {
        self.rowId = rowId
        self.headline = headline
        self.lines = lines
    }
}

/// The T2 keyboard bindings the cockpit owns; the cheat sheet (⌘/) and
/// the shortcut handlers both render from this list so the two can never
/// drift.
public enum CockpitBinding: String, CaseIterable, Sendable {
    /// Move the selection up/down (arrow keys).
    case moveUp, moveDown
    /// ⏎ — focus the selected session (tab or terminal); repo rows open
    /// in the editor.
    case focus
    /// ⌘O — open the selected repository in the favorite editor.
    case openEditor
    /// ⌘T — open the repository terminal / raise the session's terminal.
    case openTerminal
    /// ⌘M — toggle the 8 h mute window on the selected repository.
    case mute
    /// ⌘P — pin the selected session to its repository (M70 correction).
    case pin
    /// ⌘/ — the cheat sheet itself.
    case cheatSheet

    /// The binding's copy (stable English, M121 gap).
    public var title: String {
        switch self {
        case .moveUp: "Move selection up"
        case .moveDown: "Move selection down"
        case .focus: "Focus session / open repository"
        case .openEditor: "Open repository in editor"
        case .openTerminal: "Open repository in terminal"
        case .mute: "Mute repository for 8 hours"
        case .pin: "Pin session to repository"
        case .cheatSheet: "Show keyboard shortcuts"
        }
    }

    /// The shortcut glyph the cheat sheet renders.
    public var key: String {
        switch self {
        case .moveUp: "↑"
        case .moveDown: "↓"
        case .focus: "⏎"
        case .openEditor: "⌘O"
        case .openTerminal: "⌘T"
        case .mute: "⌘M"
        case .pin: "⌘P"
        case .cheatSheet: "⌘/"
        }
    }

    /// A2: every binding reads meaningfully over VoiceOver.
    public var accessibilityLabel: String { "\(key): \(title)" }
}

/// Everything one cockpit window renders for one dashboard state.
public struct CockpitState: Equatable, Sendable {
    /// The groups that survived filters/search, in display order.
    public let groups: [CockpitRepoGroup]
    /// The flat keyboard-navigable outline (repo → worktree → sessions).
    public let rows: [CockpitRow]
    /// The resolved selection (A3: stable across reordering updates).
    public let selectionId: String?
    /// The Quick Look-style detail for the selection.
    public let detail: CockpitDetail?
    /// The honest T4 state.
    public let emptyState: CockpitEmptyState
    /// The search text the state was derived for (type-to-filter).
    public let search: String
    /// The active filters the state was derived for.
    public let filters: Set<CockpitFilter>
    /// The sentence VoiceOver reads for the list (A2).
    public let accessibilityLabel: String

    /// The row for the current selection, when present.
    public var selectedRow: CockpitRow? {
        guard let selectionId else { return nil }
        return rows.first { $0.id == selectionId }
    }
}

/// The M93 derivation entry point.
public enum CockpitStateDerivation {
    /// The INV-05 row-title budget (the menu-bar rule carries over: the
    /// cockpit's fixed-width outline never stretches).
    public static let titleLimit = 38
    /// The A1 scale the budget test pins: the cockpit stays smooth at
    /// 200 sessions.
    public static let sessionBudget = 200

    /// INV-05: titles beyond 38 characters are cut on a character
    /// boundary with an ellipsis; the caller keeps the full text for the
    /// tooltip and the detail pane.
    public static func truncate(_ text: String) -> String {
        guard text.count > titleLimit else { return text }
        let cut = text.prefix(titleLimit - 1)
        return "\(cut)…"
    }

    /// The deterministic relative-age copy (M24: the clock is injected —
    /// `nowMs` decides, never `Date()`).
    public static func ageText(ms: UInt64?, nowMs: UInt64) -> String? {
        guard let ms, ms > 0 else { return nil }
        let delta = nowMs > ms ? nowMs - ms : 0
        let seconds = delta / 1000
        switch seconds {
        case 0..<60: return "just now"
        case 60..<3600: return "\(seconds / 60)m ago"
        case 3600..<86_400: return "\(seconds / 3600)h ago"
        default: return "\(seconds / 86_400)d ago"
        }
    }

    /// A3 + T3: the selection survives reordering — resolve by stable id,
    /// never by index. The preferred selection wins when still visible;
    /// otherwise the first visible *session* row takes it (⏎ focuses an
    /// agent, not a header), falling back to the first row. The honest
    /// fallback keeps A2's keyboard operability.
    public static func resolveSelection(preferred: String?, visible: [CockpitRow]) -> String? {
        if let preferred, visible.contains(where: { $0.id == preferred }) {
            return preferred
        }
        return visible.first(where: { $0.kind == .session })?.id ?? visible.first?.id
    }

    /// Derives the state the cockpit renders.
    ///
    /// - Parameters:
    ///   - payload: the folded dashboard state (`DashboardUpdate.payload`).
    ///   - connection: the honest connection lifecycle of the client.
    ///   - nowMs: epoch-ms the activity ages are evaluated against
    ///     (injected so tests are deterministic — M24's fake rule).
    ///   - search: the type-to-filter text (case-insensitive substring).
    ///   - filters: the active T1 chips (intersect).
    ///   - selection: the selection id to keep (A3).
    ///   - artifacts: the M132 catalogue page (ZIP/artifacts filters).
    public static func derive(
        payload: DashboardPayload,
        connection: ConnectionState,
        nowMs: UInt64,
        search: String,
        filters: Set<CockpitFilter>,
        selection: String?,
        artifacts: [ArtifactSummary]
    ) -> CockpitState {
        // T4 first: the honest empty states before any list work.
        let live: Bool
        var failureReason: String?
        var connecting = false
        switch connection {
        case .live, .degraded:
            live = true
        case .connecting:
            live = false
            connecting = true
        case .idle:
            live = false
        case .failed(let reason):
            live = false
            failureReason = reason
        }
        guard live else {
            // M124 T1: a live connect attempt renders the loading
            // skeletons, not the disconnected headline; `.idle` (not yet
            // started, or stopped) and `.failed` stay honestly
            // disconnected with their reason.
            let empty: CockpitEmptyState = connecting ? .loading : .disconnected(failureReason)
            return CockpitState(
                groups: [], rows: [], selectionId: nil, detail: nil,
                emptyState: empty, search: search,
                filters: filters,
                accessibilityLabel: connecting
                    ? "ContextBraid cockpit, connecting to the daemon"
                    : "ContextBraid cockpit, disconnected from the daemon"
            )
        }

        let index = CockpitArtifactIndex.index(artifacts)
        let groups = buildGroups(payload: payload, nowMs: nowMs, index: index)
        if groups.isEmpty {
            return CockpitState(
                groups: [], rows: [], selectionId: nil, detail: nil,
                emptyState: .noRepos, search: search, filters: filters,
                accessibilityLabel:
                    "ContextBraid cockpit, no repositories yet — add a repository or browse with the browser extension"
            )
        }

        let sessionRows = groups.flatMap { $0.rows.filter { $0.kind == .session } }
        if sessionRows.isEmpty {
            return CockpitState(
                groups: [], rows: [], selectionId: nil, detail: nil,
                emptyState: .noSessions, search: search, filters: filters,
                accessibilityLabel:
                    "ContextBraid cockpit, no agent sessions detected — install or enable the browser extension"
            )
        }
        if sessionRows.allSatisfy({ $0.glyph == "⚠" }) {
            // Every present session is adapter-blind (M37, INV-15).
            return CockpitState(
                groups: [], rows: [], selectionId: nil, detail: nil,
                emptyState: .adaptersBlind, search: search, filters: filters,
                accessibilityLabel:
                    "ContextBraid cockpit, the browser extension cannot read the matched pages"
            )
        }

        // T1/T2: search + filters prune rows and groups.
        let visibleGroups = groups.compactMap { group in
            filterGroup(group, search: search, filters: filters)
        }
        if visibleGroups.isEmpty {
            return CockpitState(
                groups: [], rows: [], selectionId: nil, detail: nil,
                emptyState: .noMatches, search: search, filters: filters,
                accessibilityLabel:
                    "ContextBraid cockpit, no rows match the current filters"
            )
        }

        let rows = visibleGroups.flatMap(\.rows)
        let resolved = resolveSelection(preferred: selection, visible: rows)
        let detail = resolved.flatMap { selectedId in
            buildDetail(rowId: selectedId, rows: rows, groups: visibleGroups)
        }
        let label = outlineLabel(groups: visibleGroups, sessions: rows.filter { $0.kind == .session }.count)
        return CockpitState(
            groups: visibleGroups,
            rows: rows,
            selectionId: resolved,
            detail: detail,
            emptyState: .populated,
            search: search,
            filters: filters,
            accessibilityLabel: label
        )
    }

    // MARK: Grouping (T1)

    /// Builds the repo groups: main checkouts plus their linked worktrees
    /// (M68), sessions from the workspaces' tabs and the M72 session
    /// summaries bound by repo path, artifacts from the catalogue index.
    static func buildGroups(
        payload: DashboardPayload, nowMs: UInt64, index: CockpitArtifactIndex
    ) -> [CockpitRepoGroup] {
        let mains = payload.projects.filter { ($0.worktree_of ?? "").isEmpty }
        let orphans = payload.projects.filter { project in
            guard let parent = project.worktree_of, !parent.isEmpty else { return false }
            return !mains.contains { $0.repo_name == parent }
        }

        // M72 CLI/editor sessions bind by the git-root repo path hint;
        // sessions no workspace claims surface in the honest unassigned
        // group at the end instead of disappearing.
        var claimed = Set<String>()
        var groups: [CockpitRepoGroup] = []
        for project in mains {
            groups.append(
                buildGroup(
                    project: project,
                    worktrees: payload.projects.filter { $0.worktree_of == project.repo_name },
                    sessions: payload.sessions ?? [],
                    claimed: &claimed,
                    nowMs: nowMs,
                    index: index
                )
            )
        }
        // Worktrees whose parent repo is not on the dashboard still render
        // (honest: the payload may carry a worktree alone, M68).
        for project in orphans {
            groups.append(
                buildGroup(
                    project: project,
                    worktrees: [],
                    sessions: payload.sessions ?? [],
                    claimed: &claimed,
                    nowMs: nowMs,
                    index: index
                )
            )
        }

        let unassigned = (payload.sessions ?? []).filter { summary in
            !claimed.contains(summary.id) && summary.status != .archived && !summary.archived
        }
        if !unassigned.isEmpty {
            let rows = unassigned.compactMap { sessionRow($0, nowMs: nowMs) }
            let lastActivity = unassigned.map(\.last_activity_ms).max()
            groups.append(
                CockpitRepoGroup(
                    id: "repo:unassigned", repo: "Unassigned sessions", path: "",
                    branch: nil, dirtyCount: nil, failing: false, prBadge: nil,
                    muted: false, artifactCount: unassigned.count, zipCount: 0,
                    favoriteEditor: nil, lastActivityMs: lastActivity,
                    rows: rows
                )
            )
        }

        groups.sort { $0.repo.localizedCaseInsensitiveCompare($1.repo) == .orderedAscending }
        return groups
    }

    /// Builds one repository group in display order: the repo header, the
    /// worktree rows (each followed by its sessions), then the main
    /// checkout's sessions (tabs, then M72 summaries bound by path).
    static func buildGroup(
        project: ProjectWorkspace,
        worktrees: [ProjectWorkspace],
        sessions: [SessionSummary],
        claimed: inout Set<String>,
        nowMs: UInt64,
        index: CockpitArtifactIndex
    ) -> CockpitRepoGroup {
        let muted = (project.muted_until_ms ?? 0) > nowMs
        let failing = (project.branch_ci?.state ?? "") == "failure"
        let prBadge = project.pull_request.map { "#\($0.number)" }
        let artifactCount = index.artifactCountByRepo[project.repo_path] ?? 0
        let zipCount = index.zipCountByRepo[project.repo_path] ?? 0

        var rows: [CockpitRow] = []
        var lastActivity = project.last_commit_ts.map { UInt64(max($0, 0)) * 1000 }

        // Worktrees first (M68), each followed by its own sessions — both
        // the worktree's tabs and the M72 sessions bound to its path.
        for worktree in worktrees.sorted(by: { $0.repo_name < $1.repo_name }) {
            let worktreeBranch = worktree.worktree_branch ?? worktree.git_branch
            rows.append(
                CockpitRow(
                    id: "worktree:\(worktree.repo_path)",
                    kind: .worktree,
                    title: truncate(worktree.repo_name),
                    fullTitle: "\(worktree.repo_name) — \(worktreeBranch ?? "detached HEAD")",
                    glyph: "⑂",
                    isAlert: false,
                    branch: worktreeBranch,
                    detail: dirtyDetail(worktree.dirty_files),
                    muted: (worktree.muted_until_ms ?? 0) > nowMs,
                    failing: (worktree.branch_ci?.state ?? "") == "failure"
                )
            )
            rows.append(contentsOf: tabRows(worktree, ownerRepo: worktree.repo_name, nowMs: nowMs))
            for summary in sessions where summary.repo == worktree.repo_path {
                claimed.insert(summary.id)
                if let row = sessionRow(summary, nowMs: nowMs) {
                    rows.append(row)
                    lastActivity = max(lastActivity ?? 0, summary.last_activity_ms)
                }
            }
            let worktreeActivity = worktree.last_commit_ts.map { UInt64(max($0, 0)) * 1000 }
            lastActivity = max(lastActivity ?? 0, worktreeActivity ?? 0)
        }

        // The main checkout's tab sessions, then the M72 sessions bound to
        // the main repo path.
        rows.append(contentsOf: tabRows(project, ownerRepo: project.repo_name, nowMs: nowMs))
        for tab in project.tabs {
            lastActivity = max(lastActivity ?? 0, tab.updated_at_ms)
        }
        for summary in sessions where summary.repo == project.repo_path {
            claimed.insert(summary.id)
            if let row = sessionRow(summary, nowMs: nowMs) {
                rows.append(row)
                lastActivity = max(lastActivity ?? 0, summary.last_activity_ms)
            }
        }

        let repoRow = CockpitRow(
            id: "repo:\(project.repo_name)",
            kind: .repo,
            title: truncate(project.repo_name),
            fullTitle: repoFullTitle(project),
            glyph: failing ? "✗" : (muted ? "~" : (project.tabs.contains { $0.status == .working } ? "●" : "○")),
            isAlert: failing,
            branch: project.git_branch,
            detail: groupDetail(
                project: project, artifactCount: artifactCount, zipCount: zipCount, nowMs: nowMs
            ),
            muted: muted,
            failing: failing,
            prBadge: prBadge,
            lastActivityMs: lastActivity
        )

        return CockpitRepoGroup(
            id: "repo:\(project.repo_name)",
            repo: project.repo_name,
            path: project.repo_path,
            branch: project.git_branch,
            dirtyCount: project.dirty_files,
            failing: failing,
            prBadge: prBadge,
            muted: muted,
            artifactCount: artifactCount,
            zipCount: zipCount,
            favoriteEditor: project.favorite_editor,
            lastActivityMs: lastActivity,
            rows: [repoRow] + rows
        )
    }

    /// One M72 session summary as an outline row (INV-15: archived rows
    /// are terminal — the inbox owns surfacing them, the outline does not;
    /// both the aged status and the user-actioned archived flag hide it).
    static func sessionRow(_ summary: SessionSummary, nowMs: UInt64) -> CockpitRow? {
        guard summary.status != .archived, !summary.archived else { return nil }
        let title = summary.title ?? summary.conversation_id
        let full = "\(summary.agent_id) — \(title) (\(summary.kind.rawValue))"
        return CockpitRow(
            id: "session:\(summary.id)",
            kind: .session,
            title: truncate(title),
            fullTitle: full,
            glyph: glyph(forSessionStatus: summary.status),
            isAlert: summary.status == .blind,
            statusWord: AccessibilityPresentation.statusIndicator(status: summary.status.rawValue).word,
            branch: nil,
            detail: "\(summary.kind.rawValue) · \(ageText(ms: summary.last_activity_ms, nowMs: nowMs) ?? "unknown age")",
            session: CockpitSessionEvidence(
                conversationId: summary.conversation_id,
                platform: summary.agent_id,
                statusText: summary.status.rawValue
            )
        )
    }

    /// The tab session rows of one workspace (web + editor agents).
    static func tabRows(_ project: ProjectWorkspace, ownerRepo: String, nowMs: UInt64) -> [CockpitRow] {
        project.tabs.map { tab in
            // M69 A2: why each bound tab rides this workspace, strongest
            // signal first — the detail pane renders the explanation.
            let matchReasons = project.match_details?.first {
                $0.tab_id == tab.tab_id && $0.window_id == tab.window_id
            }?.reasons ?? []
            let full = "\(ownerRepo): \(tab.title)"
            return CockpitRow(
                id: "session:\(ownerRepo):\(tab.window_id):\(tab.tab_id)",
                kind: .session,
                title: truncate(tab.title),
                fullTitle: full,
                glyph: glyph(forTab: tab),
                isAlert: tab.status == .needsAttention || tab.adapter_health?.state == .blind,
                statusWord: AccessibilityPresentation.statusIndicator(status: statusText(forTab: tab)).word,
                branch: tab.branch ?? project.git_branch,
                detail: "\(tab.browser) · \(ageText(ms: tab.updated_at_ms, nowMs: nowMs) ?? "unknown age")",
                muted: (project.muted_until_ms ?? 0) > nowMs,
                failing: (project.branch_ci?.state ?? "") == "failure",
                lastActivityMs: tab.updated_at_ms,
                session: CockpitSessionEvidence(
                    browser: tab.browser,
                    windowId: tab.window_id,
                    tabId: tab.tab_id,
                    tty: tab.tty,
                    remoteHost: tab.remote_host,
                    conversationId: tab.conversation_id ?? tab.url,
                    platform: tab.browser,
                    url: tab.url,
                    statusText: statusText(forTab: tab),
                    matchReasons: matchReasons
                )
            )
        }
    }

    /// The compact status glyph for a tab (the menu-bar vocabulary,
    /// INV-05; blind gets the honest ⚠).
    static func glyph(forTab tab: TabContextPayload) -> String {
        if tab.adapter_health?.state == .blind {
            return "⚠"
        }
        switch tab.status {
        case .needsAttention: return "⚡"
        case .working: return "●"
        case .completed: return "✓"
        case .idle: return "~"
        }
    }

    /// The honest status word for a tab (INV-15: blind is its own state).
    static func statusText(forTab tab: TabContextPayload) -> String {
        if tab.adapter_health?.state == .blind {
            return "blind"
        }
        return tab.status.rawValue
    }

    /// The M72 status vocabulary as a glyph (INV-15: stale/blind/unknown
    /// are distinct, never folded into idle).
    static func glyph(forSessionStatus status: SessionStatus) -> String {
        switch status {
        case .live: "●"
        case .stale: "~"
        case .unknown: "~"
        case .blind: "⚠"
        case .archived: "✓"
        }
    }

    static func dirtyDetail(_ dirty: Int?) -> String? {
        guard let dirty, dirty > 0 else { return nil }
        return dirty == 1 ? "1 modified file" : "\(dirty) modified files"
    }

    static func repoFullTitle(_ project: ProjectWorkspace) -> String {
        var parts = [project.repo_name]
        if let branch = project.git_branch {
            parts.append(branch)
        }
        if let dirty = project.dirty_files, dirty > 0 {
            parts.append("\(dirty) modified")
        }
        return parts.joined(separator: " — ")
    }

    static func groupDetail(
        project: ProjectWorkspace, artifactCount: Int, zipCount: Int, nowMs: UInt64
    ) -> String? {
        var parts: [String] = []
        if let dirty = project.dirty_files, dirty > 0 {
            parts.append(dirty == 1 ? "1 modified file" : "\(dirty) modified files")
        }
        if zipCount > 0 {
            parts.append("\(zipCount) ZIP")
        }
        if artifactCount > zipCount {
            parts.append("\(artifactCount) artifacts")
        }
        if let age = ageText(ms: project.last_commit_ts.map { UInt64(max($0, 0)) * 1000 }, nowMs: nowMs) {
            parts.append("commit \(age)")
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    // MARK: Search + filters (T1/T2)

    /// Applies search + the T1 filters to one group; returns nil when the
    /// group is filtered out. Repo-level filters (zip/artifacts/muted)
    /// keep whole groups; row-level filters (search/attention/working)
    /// prune session rows, keep the matching header rows, and drop the
    /// group when nothing survives — a filter for attention rows must not
    /// leave bare repo headers behind.
    static func filterGroup(
        _ group: CockpitRepoGroup, search: String, filters: Set<CockpitFilter>
    ) -> CockpitRepoGroup? {
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        var rows = group.rows

        if !query.isEmpty {
            rows = pruning(rows, group: group) { row in
                rowSearchText(row).localizedCaseInsensitiveContains(query)
            }
        }
        if filters.contains(.attention) {
            rows = pruning(rows, group: group) { row in
                row.kind != .session || row.isAlert || row.failing
            }
        }
        if filters.contains(.working) {
            rows = pruning(rows, group: group) { row in
                row.kind != .session || row.glyph == "●"
            }
        }
        if filters.contains(.zip) && group.zipCount == 0 {
            return nil
        }
        if filters.contains(.artifacts) && group.artifactCount == 0 {
            return nil
        }
        if filters.contains(.muted) && !group.muted {
            return nil
        }
        if rows.isEmpty {
            return nil
        }
        return CockpitRepoGroup(
            id: group.id, repo: group.repo, path: group.path, branch: group.branch,
            dirtyCount: group.dirtyCount, failing: group.failing, prBadge: group.prBadge,
            muted: group.muted, artifactCount: group.artifactCount, zipCount: group.zipCount,
            favoriteEditor: group.favoriteEditor, lastActivityMs: group.lastActivityMs,
            rows: rows
        )
    }

    /// One row-level pruning pass: keep the rows the predicate admits plus
    /// the group's repo header whenever admitted session rows survive —
    /// the outline stays rooted without leaving header-only groups.
    static func pruning(
        _ rows: [CockpitRow], group: CockpitRepoGroup, _ predicate: (CockpitRow) -> Bool
    ) -> [CockpitRow] {
        let admitted = rows.filter(predicate)
        guard admitted.contains(where: { $0.kind == .session }) else {
            // No session rows survive: the row-level filter wants session
            // rows this group does not have — drop the group's outline.
            return []
        }
        let header = rows.first { $0.id == group.id }
        if let header, !admitted.contains(where: { $0.id == header.id }) {
            return [header] + admitted
        }
        return admitted
    }

    /// The haystack one row matches against (T2 type-to-filter).
    static func rowSearchText(_ row: CockpitRow) -> String {
        var parts = [row.fullTitle, row.title, row.branch ?? ""]
        if let session = row.session {
            parts.append(session.conversationId)
            parts.append(session.platform)
            parts.append(session.url ?? "")
        }
        return parts.joined(separator: " ")
    }

    // MARK: Detail pane (T2)

    /// Builds the Quick Look-style detail for one selected row: the repo
    /// facts on repo/worktree rows, the session facts + the M69 match
    /// explanation + artifact badges on session rows.
    static func buildDetail(
        rowId: String, rows: [CockpitRow], groups: [CockpitRepoGroup]
    ) -> CockpitDetail? {
        guard let row = rows.first(where: { $0.id == rowId }) else { return nil }
        let owningGroup = groups.first { group in
            group.id == rowId || group.rows.contains { $0.id == rowId }
        }
        var lines: [CockpitDetailLine] = []
        if let branch = row.branch {
            lines.append(CockpitDetailLine(label: "Branch", value: branch))
        }
        if let detail = row.detail {
            lines.append(CockpitDetailLine(label: "Activity", value: detail))
        }
        if let session = row.session {
            lines.append(CockpitDetailLine(label: "Status", value: session.statusText))
            if let browser = session.browser {
                lines.append(CockpitDetailLine(label: "Browser", value: browser))
            }
            if let url = session.url {
                lines.append(CockpitDetailLine(label: "URL", value: url))
            }
            lines.append(CockpitDetailLine(label: "Conversation", value: session.conversationId))
            if let tty = session.tty {
                lines.append(CockpitDetailLine(label: "Terminal", value: tty))
            }
            if !session.matchReasons.isEmpty {
                lines.append(
                    CockpitDetailLine(label: "Match", value: session.matchReasons.joined(separator: "; "))
                )
            }
        }
        if let group = owningGroup {
            if group.artifactCount > 0 {
                lines.append(CockpitDetailLine(label: "Artifacts", value: "\(group.artifactCount) captured"))
            }
            if group.zipCount > 0 {
                lines.append(CockpitDetailLine(label: "ZIP", value: "\(group.zipCount) captured"))
            }
            if let editor = group.favoriteEditor {
                lines.append(CockpitDetailLine(label: "Editor", value: editor))
            }
            if !group.path.isEmpty {
                lines.append(CockpitDetailLine(label: "Path", value: group.path))
            }
        }
        return CockpitDetail(rowId: rowId, headline: row.fullTitle, lines: lines)
    }

    /// A2: the list-level sentence VoiceOver reads.
    static func outlineLabel(groups: [CockpitRepoGroup], sessions: Int) -> String {
        let repoWord = groups.count == 1 ? "repository" : "repositories"
        let sessionWord = sessions == 1 ? "session" : "sessions"
        return "ContextBraid cockpit, \(groups.count) \(repoWord), \(sessions) \(sessionWord)"
    }
}

/// The outline's shared row geometry (M124 T1/A2,
/// `docs/milestones/M124.md`). A layout jump needs two different heights
/// for the same row slot; one constant shared by the populated row, the
/// detail-row stack and the M124 loading skeletons makes that impossible
/// by construction — the views render from these values and
/// `CockpitStateTests` pins the contract.
public enum CockpitRowMetrics {
    /// The fixed height of one outline row, populated or skeleton. Fixed
    /// on purpose: row content varies (badges, subtitles), the slot never
    /// does (A2 "no layout jumps when data updates").
    public static let rowHeight: CGFloat = 34
    /// The status-glyph column width the row and the skeleton share.
    public static let glyphWidth: CGFloat = 18
    /// The skeleton bars' corner radius.
    public static let skeletonRadius: CGFloat = 3
    /// The vertical rhythm between skeleton rows (the populated list
    /// rides the sidebar list's own spacing; the skeleton mirrors the
    /// row's two-line stack).
    public static let skeletonSpacing: CGFloat = 8
    /// How many skeleton rows the loading outline renders — roughly the
    /// shape of a populated dashboard (three groups, six rows).
    public static let skeletonRowCount = 6
}
