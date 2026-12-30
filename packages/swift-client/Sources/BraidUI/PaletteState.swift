// `PaletteState.swift` — the global command palette's decision core
// (M94 T1/T3/T4, `docs/milestones/M94.md`).
//
// A pure derivation from the folded dashboard payload (M8), the M132
// artifact catalogue and the local frecency table onto everything the
// palette window renders: the fuzzy switcher across repos, worktrees,
// sessions, artifacts and actions with the T1 prefix commands (`>`
// actions, `@` sessions, `#` repos), the local frecency ranking and
// recent items, the per-result actions, the T3 match explanations and
// the T2 quick-toggle plan. ADR 0020 §4: SwiftUI owns the declarative
// surface — this file owns none of it, so every rule here is
// unit-testable off-AppKit (the `CockpitState` precedent, M93).
//
// Invariants this module carries:
// - INV-05: result titles are truncated (≤ 38 chars) with the full text
//   kept for the tooltip, detail and VoiceOver.
// - INV-15: every state is honest — `disconnected` while no session is
//   live, first-run `noData` never fakes results, a non-matching query
//   says so.
// - M24: the clock rides the call (`nowMs` decides ages and recency
//   decay, never `Date()`).

import BraidClient
import Foundation

/// The T1 scope prefixes: bare text searches everything, `>` scopes the
/// built-in actions, `@` sessions and `#` repositories/worktrees.
public enum PaletteScope: String, CaseIterable, Sendable, Equatable {
    /// Every result kind (the default).
    case all
    /// The `>` prefix: the built-in command catalogue.
    case actions
    /// The `@` prefix: agent sessions (web, editor companion, CLI).
    case sessions
    /// The `#` prefix: repositories and worktrees.
    case repos

    /// The scope's prefix character, when it scopes.
    public var prefix: String? {
        switch self {
        case .all: nil
        case .actions: ">"
        case .sessions: "@"
        case .repos: "#"
        }
    }

    /// The scope's copy (stable English until the Swift i18n surface
    /// joins the M121 pipeline — the M92 deviation precedent).
    public var title: String {
        switch self {
        case .all: "Everything"
        case .actions: "Actions"
        case .sessions: "Sessions"
        case .repos: "Repos"
        }
    }

    /// A2: the scope reads meaningfully over VoiceOver.
    public var accessibilityLabel: String {
        switch self {
        case .all: "Search everything"
        case .actions: "Search the built-in actions"
        case .sessions: "Search the agent sessions"
        case .repos: "Search the repositories"
        }
    }
}

/// One parsed palette query: the T1 scope plus the free-text remainder.
public struct PaletteQuery: Equatable, Sendable {
    /// The scope the prefix selected (`.all` without one).
    public let scope: PaletteScope
    /// The trimmed text after the prefix.
    public let text: String

    public init(scope: PaletteScope, text: String) {
        self.scope = scope
        self.text = text
    }

    /// T1: `>` actions, `@` sessions, `#` repos; the prefix only scopes
    /// when it leads the query; whitespace is never part of the text.
    public static func parse(_ raw: String) -> PaletteQuery {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = trimmed.first else {
            return PaletteQuery(scope: .all, text: "")
        }
        switch first {
        case ">":
            return PaletteQuery(
                scope: .actions,
                text: trimmed.dropFirst().trimmingCharacters(in: .whitespacesAndNewlines)
            )
        case "@":
            return PaletteQuery(
                scope: .sessions,
                text: trimmed.dropFirst().trimmingCharacters(in: .whitespacesAndNewlines)
            )
        case "#":
            return PaletteQuery(
                scope: .repos,
                text: trimmed.dropFirst().trimmingCharacters(in: .whitespacesAndNewlines)
            )
        default:
            return PaletteQuery(scope: .all, text: trimmed)
        }
    }
}

/// The built-in `>` commands. `openCockpit`/`openSettings` route through
/// the view's `openWindow`/`openSettings` (`uiRoute` on the view model);
/// `togglePause` rides the real v1 shim + the honest read-back (M92 T3).
public enum PaletteCommand: String, CaseIterable, Sendable, Equatable {
    /// Opens the cockpit window (M93).
    case openCockpit
    /// Opens the settings window (M92).
    case openSettings
    /// Flips the "Pause ContextBraid" gate (M91 T4 seam).
    case togglePause

    /// The command copy follows the honest daemon state (INV-15).
    public func title(paused: Bool) -> String {
        switch self {
        case .openCockpit: "Open Cockpit"
        case .openSettings: "Settings…"
        case .togglePause: paused ? "Resume ContextBraid" : "Pause ContextBraid"
        }
    }

    /// A2: every command reads meaningfully over VoiceOver.
    public var accessibilityLabel: String {
        switch self {
        case .openCockpit: "Open the ContextBraid cockpit window"
        case .openSettings: "Open ContextBraid settings"
        case .togglePause: "Pause or resume ContextBraid notifications"
        }
    }
}

/// One per-result action (T1). `isDefault` marks the ⏎ action; the first
/// entry is always the default so the view can render the hint from the
/// row itself.
public struct PaletteAction: Identifiable, Equatable, Sendable {
    /// The stable action id the view model dispatches on.
    public let id: String
    /// The copy (stable English, M121 gap).
    public let title: String
    /// Whether ⏎ runs this action.
    public let isDefault: Bool

    public init(id: String, title: String, isDefault: Bool) {
        self.id = id
        self.title = title
        self.isDefault = isDefault
    }
}

/// The addressing facts one result's actions ride — the real seams the
/// view model dispatches through (`tab.focus`, `repo.open`,
/// `terminal.focus`, `repo.mute`, `learning.correct`).
public enum PaletteEvidence: Equatable, Sendable {
    /// A repository or worktree path the daemon can open.
    case repo(path: String, name: String)
    /// One agent session: the cockpit's session evidence plus the owning
    /// repository facts the editor/terminal/mute/pin actions need.
    case session(CockpitSessionEvidence, repoPath: String, repoName: String)
    /// One M131 artifact and its owning repository path, when bound.
    case artifact(id: String, repoPath: String?)
    /// One built-in command.
    case command(PaletteCommand)
}

/// What one palette result is one row of (T1's switcher breadth).
public enum PaletteResultKind: String, Sendable, Equatable {
    /// A repository (the main checkout).
    case repo
    /// A linked worktree (M68).
    case worktree
    /// One agent session: a browser tab (M34+), an editor companion (M58)
    /// or a CLI run (M72 session identity).
    case session
    /// One captured artifact (M132 catalogue).
    case artifact
    /// One built-in command (the `>` actions).
    case action

    /// The kind word the VoiceOver label leads with (A2).
    public var label: String {
        switch self {
        case .repo: "Repository"
        case .worktree: "Worktree"
        case .session: "Session"
        case .artifact: "Artifact"
        case .action: "Command"
        }
    }
}

/// One palette result row. `id` is stable across feeds (the A3 spirit —
/// the selection rides ids, never indices).
public struct PaletteResult: Identifiable, Equatable, Sendable {
    /// `repo:<name>` / `worktree:<path>` / `session:<…>` /
    /// `artifact:<id>` / `action:<case>` (the cockpit row vocabulary).
    public let id: String
    public let kind: PaletteResultKind
    /// The truncated row title (INV-05).
    public let title: String
    /// The full text the tooltip and VoiceOver carry (INV-05, A2).
    public let fullTitle: String
    /// The subtitle line: path, branch, browser, age or artifact state.
    public let subtitle: String?
    /// The compact status glyph (the menu-bar vocabulary, INV-05).
    public let glyph: String
    /// True when the glyph is an alert the user must look at (coral tint).
    public let isAlert: Bool
    /// The T3 matching explanation ("why is this tab here"), the M69
    /// reasons strongest signal first; `nil` when the row has no match
    /// story.
    public let explanation: String?
    /// The per-result actions; the first is the ⏎ default when non-empty.
    public let actions: [PaletteAction]
    /// The addressing facts the actions ride.
    public let evidence: PaletteEvidence

    public init(
        id: String, kind: PaletteResultKind, title: String, fullTitle: String,
        subtitle: String?, glyph: String, isAlert: Bool, explanation: String?,
        actions: [PaletteAction], evidence: PaletteEvidence
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.fullTitle = fullTitle
        self.subtitle = subtitle
        self.glyph = glyph
        self.isAlert = isAlert
        self.explanation = explanation
        self.actions = actions
        self.evidence = evidence
    }

    /// The ⏎ action, when the row has one.
    public var defaultAction: PaletteAction? {
        actions.first { $0.isDefault }
    }

    /// A2: the label VoiceOver reads for the row — kind, full text and
    /// the match story when there is one (T3).
    public var accessibilityLabel: String {
        var parts = ["\(kind.label) \(fullTitle)"]
        if let subtitle {
            parts.append(subtitle)
        }
        if let explanation {
            parts.append("why: \(explanation)")
        }
        return parts.joined(separator: ", ")
    }
}

/// The honest empty/first-run states; the view renders one at a time and
/// the derivation picks it from wire facts only (INV-15).
public enum PaletteEmptyState: Equatable, Sendable {
    /// No live daemon session; carries the failure reason when known.
    case disconnected(String?)
    /// Live, but nothing is tracked yet (no repos, no sessions, no
    /// artifacts) — the honest first run.
    case noData
    /// Live with data, but the query matches nothing.
    case noMatches
    /// The palette has results to render.
    case populated
}

public extension PaletteEmptyState {
    /// M125 T1 (`docs/milestones/M125.md`): the primary remedy this state
    /// carries. A dropped session reconnects; the first run needs the
    /// `braid repos add` command on the clipboard; a no-match clears the
    /// palette's own query (A2: no dead end).
    var remedy: StateRemedy {
        switch self {
        case .disconnected:
            return .reconnect
        case .noData:
            return .copyReposAdd
        case .noMatches:
            return .clearSearchAndFilters
        case .populated:
            return .docsLinkOnly
        }
    }
}

/// The T2 quick-toggle plan (A2): "the previous project" the ⌥⇥-style
/// toggle switches editor + browser + terminal context onto, with the
/// evidence each verb needs. The view model composes the switch through
/// the real verbs; `terminal` `nil` means the repository terminal is the
/// honest fallback.
public struct QuickTogglePlan: Equatable, Sendable {
    /// The target workspace's repository name (the frecency key).
    public let repoName: String
    /// The target workspace's path (`repo.open`).
    public let repoPath: String
    /// The target's most recent tab (`tab.focus`), when it has one.
    public let browserTab: CockpitSessionEvidence?
    /// The target's terminal-backed session (`terminal.focus`), when it
    /// has one.
    public let terminal: CockpitSessionEvidence?

    public init(
        repoName: String, repoPath: String,
        browserTab: CockpitSessionEvidence?, terminal: CockpitSessionEvidence?
    ) {
        self.repoName = repoName
        self.repoPath = repoPath
        self.browserTab = browserTab
        self.terminal = terminal
    }
}

/// Everything one palette window renders for one dashboard state.
public struct PaletteState: Equatable, Sendable {
    /// The ranked results in display order (capped at `maxResults`).
    public let results: [PaletteResult]
    /// The resolved selection (stable across background updates).
    public let selectionId: String?
    /// The honest state (INV-15).
    public let emptyState: PaletteEmptyState
    /// The parsed query the state was derived for.
    public let query: PaletteQuery
    /// The T2 plan, `nil` with fewer than two distinct workspaces.
    public let quickToggle: QuickTogglePlan?
    /// The sentence VoiceOver reads for the list (A2).
    public let accessibilityLabel: String

    /// The result for the current selection, when present.
    public var selectedResult: PaletteResult? {
        guard let selectionId else { return nil }
        return results.first { $0.id == selectionId }
    }
}

/// T1: the local frecency table — selection frequency with a 30-day
/// recency decay, injected clock, JSON-encodable for the local store.
public struct FrecencyTable: Equatable, Sendable, Codable {
    /// One entry: the result key, its hit count and the last selection.
    public struct Entry: Equatable, Sendable, Codable {
        public let key: String
        public var hits: Int
        public var lastSelectedMs: UInt64

        public init(key: String, hits: Int, lastSelectedMs: UInt64) {
            self.key = key
            self.hits = hits
            self.lastSelectedMs = lastSelectedMs
        }
    }

    private var entriesByKey: [String: Entry] = [:]

    public init() {}

    /// Builds from persisted entries; duplicate keys keep the latest row.
    public init(entries: [Entry]) {
        for entry in entries {
            entriesByKey[entry.key] = entry
        }
    }

    /// The entries, deterministically ordered (hits desc, key asc).
    public var entries: [Entry] {
        entriesByKey.values.sorted { lhs, rhs in
            if lhs.hits != rhs.hits {
                return lhs.hits > rhs.hits
            }
            return lhs.key < rhs.key
        }
    }

    /// Records one selection of `key` at the injected `nowMs`.
    public mutating func bump(_ key: String, atMs nowMs: UInt64) {
        var entry = entriesByKey[key] ?? Entry(key: key, hits: 0, lastSelectedMs: 0)
        entry.hits += 1
        entry.lastSelectedMs = nowMs
        entriesByKey[key] = entry
    }

    /// The weight in `[0, 1]`: frequency (saturating at 5 hits) times the
    /// recency decay over a 30-day window. Never-selected weighs zero.
    public func weight(_ key: String, atMs nowMs: UInt64) -> Double {
        guard let entry = entriesByKey[key] else { return 0 }
        let frequency = min(1.0, Double(entry.hits) / 5.0)
        let ageMs = nowMs > entry.lastSelectedMs ? nowMs - entry.lastSelectedMs : 0
        let recency = max(0.0, 1.0 - Double(ageMs) / 2_592_000_000.0)
        return frequency * recency
    }

    /// The last selection stamp (0 when never selected) — the recents
    /// ordering's second key.
    public func lastSelectedMs(_ key: String) -> UInt64 {
        entriesByKey[key]?.lastSelectedMs ?? 0
    }
}

/// The local persistence seam for [`FrecencyTable`] (T1's "local").
public protocol PaletteRecentsStoring: Sendable {
    /// Loads the table; a missing store means "no recents yet".
    func load() -> FrecencyTable
    /// Persists the table after every selection bump.
    func save(_ table: FrecencyTable)
}

/// The JSON file store (Application Support by default). Persistence is
/// best-effort: a missing or corrupt file resets to an empty table and a
/// failed write is dropped — the palette never fabricates recents to
/// paper over I/O (INV-15), it just ranks by the feed instead.
public final class FileRecentsStore: PaletteRecentsStoring, @unchecked Sendable {
    private let url: URL

    /// The explicit-location store (tests inject a temporary directory).
    public init(url: URL) {
        self.url = url
    }

    /// The default local store: `Application Support/ContextBraid`.
    public convenience init() {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let directory = base.appendingPathComponent("ContextBraid", isDirectory: true)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        self.init(url: directory.appendingPathComponent("palette-recents.json"))
    }

    public func load() -> FrecencyTable {
        guard let data = try? Data(contentsOf: url) else { return FrecencyTable() }
        return (try? JSONDecoder().decode(FrecencyTable.self, from: data)) ?? FrecencyTable()
    }

    public func save(_ table: FrecencyTable) {
        guard let data = try? JSONEncoder().encode(table) else { return }
        try? data.write(to: url, options: .atomic)
    }
}

/// The T1 fuzzy matcher: a case-insensitive subsequence scorer whose
/// dynamic program finds the *best* match position (not the first greedy
/// one). Base 10 per matched character; the first query character earns
/// +25 for starting on a word boundary (or at the haystack head) and +40
/// more for prefixing the haystack; every further query character earns
/// +15 when it continues contiguously — so prefix and contiguous matches
/// always outrank scattered word-start matches.
/// `nil` when the query is not a subsequence.
public enum FuzzyMatcher {
    public static func score(query: String, haystack: String) -> Int? {
        let queryScalars = Array(query.lowercased().unicodeScalars)
        let haystackScalars = Array(haystack.lowercased().unicodeScalars)
        let m = queryScalars.count
        let n = haystackScalars.count
        guard m > 0, n >= m else { return nil }

        // dp[j][i]: the best score matching query[j...m-1] with query[j]
        // placed at a haystack position >= i. Iterated from the query's
        // tail so each round is a single suffix sweep — O(m · n).
        var below = [Int?](repeating: nil, count: n + 1)
        var here = [Int?](repeating: nil, count: n + 1)
        for j in stride(from: m - 1, through: 0, by: -1) {
            here[n] = nil
            var i = n - 1
            while i >= 0 {
                var best = i + 1 <= n ? here[i + 1] : nil
                if haystackScalars[i] == queryScalars[j] {
                    let take: Int
                    if j == m - 1 {
                        take = positionScore(queryIndex: j, haystackIndex: i, query: queryScalars, haystack: haystackScalars)
                    } else if let rest = below[i + 1] {
                        take = positionScore(queryIndex: j, haystackIndex: i, query: queryScalars, haystack: haystackScalars) + rest
                    } else {
                        take = Int.min
                    }
                    if take != Int.min {
                        best = best.map { max($0, take) } ?? take
                    }
                }
                here[i] = best
                i -= 1
            }
            below = here
            if j > 0 {
                here = [Int?](repeating: nil, count: n + 1)
            }
        }
        return below[0]
    }

    /// The score of placing `query[j]` at `haystack[i]`: the base plus
    /// the boundary/prefix bonuses on the match's first character and the
    /// adjacency bonus on every continuation.
    private static func positionScore(
        queryIndex: Int, haystackIndex: Int, query: [Unicode.Scalar], haystack: [Unicode.Scalar]
    ) -> Int {
        var score = 10
        if queryIndex == 0 {
            if haystackIndex == 0 || !isWordCharacter(haystack[haystackIndex - 1]) {
                score += 25
            }
            if haystackIndex == 0 {
                score += 40
            }
        } else if haystackIndex > 0 && haystack[haystackIndex - 1] == query[queryIndex - 1] {
            score += 15
        }
        return score
    }

    private static func isWordCharacter(_ scalar: Unicode.Scalar) -> Bool {
        CharacterSet.alphanumerics.contains(scalar)
    }
}

/// One ranking candidate: the result plus its search haystack and feed
/// position (the recents ordering's final tie-break).
struct PaletteCandidate {
    let result: PaletteResult
    let haystack: String
    let feedIndex: Int
}

/// The keyboard bindings the palette owns; the window's shortcut map and
/// its footer render from this list so the two can never drift (the
/// `CockpitBinding` precedent, M93).
public enum PaletteBinding: String, CaseIterable, Sendable {
    /// Move the selection up/down (arrow keys).
    case moveUp, moveDown
    /// ⏎ — run the selected result's default action.
    case runDefault
    /// ⌥⇥ — the T2 quick toggle to the previous workspace (A2).
    case quickToggle
    /// The T1 scope prefixes.
    case actionsScope, sessionsScope, reposScope
    /// Clear the query (esc).
    case clearQuery
    /// The ⌘/ cheat-sheet overlay (the map's per-window entry).
    case cheatSheet

    /// The binding's copy (stable English, M121 gap).
    public var title: String {
        switch self {
        case .moveUp: "Move the selection up"
        case .moveDown: "Move the selection down"
        case .runDefault: "Run the selected result"
        case .quickToggle: "Toggle to the previous workspace (editor, browser and terminal)"
        case .actionsScope: "Scope to actions"
        case .sessionsScope: "Scope to sessions"
        case .reposScope: "Scope to repositories"
        case .clearQuery: "Clear the query"
        case .cheatSheet: "Show keyboard shortcuts"
        }
    }

    /// The key the footer renders.
    public var key: String {
        switch self {
        case .moveUp: "↑"
        case .moveDown: "↓"
        case .runDefault: "⏎"
        case .quickToggle: "⌥⇥"
        case .actionsScope: ">"
        case .sessionsScope: "@"
        case .reposScope: "#"
        case .clearQuery: "esc"
        case .cheatSheet: "⌘/"
        }
    }

    /// A2: every binding reads meaningfully over VoiceOver.
    public var accessibilityLabel: String { "\(key): \(title)" }
}

/// The M94 derivation entry point.
public enum PaletteStateDerivation {
    /// The INV-05 result-title budget (the menu-bar/cockpit rule).
    public static let titleLimit = 38
    /// The rendered list's cap (the palette never renders unbounded).
    public static let maxResults = 20
    /// The empty-query recents cap (T1's recent items).
    public static let recentsLimit = 8
    /// The catalogue page the derivation reads (the M93 scale answer).
    public static let sessionBudget = 250
    /// T4: the first result must render inside 30 ms after a keystroke.
    public static let latencyBudgetMs: UInt64 = 30

    /// INV-05: titles beyond 38 characters are cut on a character
    /// boundary with an ellipsis; the caller keeps the full text for the
    /// tooltip and VoiceOver.
    public static func truncate(_ text: String) -> String {
        guard text.count > titleLimit else { return text }
        let cut = text.prefix(titleLimit - 1)
        return "\(cut)…"
    }

    /// A3: the selection survives reordering — resolve by stable id,
    /// never by index; an unknown or absent preference selects the first
    /// result (the palette always has a keyboard destination).
    public static func resolveSelection(preferred: String?, visible: [PaletteResult]) -> String? {
        if let preferred, visible.contains(where: { $0.id == preferred }) {
            return preferred
        }
        return visible.first?.id
    }

    /// Derives the state the palette renders.
    ///
    /// - Parameters:
    ///   - payload: the folded dashboard state (`DashboardUpdate.payload`).
    ///   - connection: the honest connection lifecycle of the client.
    ///   - nowMs: epoch-ms ages and recency decay are evaluated against
    ///     (injected so tests are deterministic — M24's fake rule).
    ///   - query: the raw search field text (T1 grammar).
    ///   - frecency: the local table (T1 ranking + recents).
    ///   - artifacts: the M132 catalogue page.
    ///   - paused: the honest pause flag (the `togglePause` copy).
    ///   - selection: the selection id to keep (A3).
    public static func derive(
        payload: DashboardPayload,
        connection: ConnectionState,
        nowMs: UInt64,
        query: String,
        frecency: FrecencyTable,
        artifacts: [ArtifactSummary],
        paused: Bool,
        selection: String? = nil
    ) -> PaletteState {
        let parsed = PaletteQuery.parse(query)
        switch connection {
        case .live, .degraded:
            break
        case .idle, .connecting:
            return PaletteState(
                results: [], selectionId: nil, emptyState: .disconnected(nil),
                query: parsed, quickToggle: nil,
                accessibilityLabel: "ContextBraid palette, disconnected from the daemon"
            )
        case .failed(let reason):
            return PaletteState(
                results: [], selectionId: nil, emptyState: .disconnected(reason),
                query: parsed, quickToggle: nil,
                accessibilityLabel: "ContextBraid palette, disconnected from the daemon"
            )
        }

        let plan = quickTogglePlan(payload: payload)
        let candidates = buildCandidates(
            payload: payload, nowMs: nowMs, artifacts: artifacts, paused: paused
        )
        let hasData = candidates.contains { $0.result.kind != .action }
        guard hasData else {
            return PaletteState(
                results: [], selectionId: nil, emptyState: .noData, query: parsed,
                quickToggle: plan,
                accessibilityLabel:
                    "ContextBraid palette, nothing tracked yet — add a repository or browse with the browser extension installed"
            )
        }

        let ranked = rank(candidates, query: parsed, frecency: frecency, nowMs: nowMs)
        guard !ranked.isEmpty else {
            return PaletteState(
                results: [], selectionId: nil, emptyState: .noMatches, query: parsed,
                quickToggle: plan,
                accessibilityLabel: "ContextBraid palette, no results match the query"
            )
        }

        let results = Array(ranked.prefix(maxResults))
        let resolved = resolveSelection(preferred: selection, visible: results)
        return PaletteState(
            results: results, selectionId: resolved, emptyState: .populated,
            query: parsed, quickToggle: plan,
            accessibilityLabel: "ContextBraid palette, \(results.count) results"
        )
    }

    // MARK: Candidate building (T1's switcher breadth)

    /// Builds every candidate in feed order: repos (with their worktrees
    /// and tab sessions), the M72 session summaries, the M132 artifacts,
    /// then the built-in commands — the cold-recents ordering follows it.
    static func buildCandidates(
        payload: DashboardPayload, nowMs: UInt64, artifacts: [ArtifactSummary], paused: Bool
    ) -> [PaletteCandidate] {
        var candidates: [PaletteCandidate] = []
        func add(_ result: PaletteResult, haystack: String) {
            candidates.append(
                PaletteCandidate(result: result, haystack: haystack, feedIndex: candidates.count)
            )
        }

        let mains = payload.projects.filter { ($0.worktree_of ?? "").isEmpty }
        let worktrees = payload.projects.filter { project in
            guard let parent = project.worktree_of, !parent.isEmpty else { return false }
            return mains.contains { $0.repo_name == parent }
        }

        for project in mains {
            add(
                repoResult(project, nowMs: nowMs),
                haystack: repoHaystack(project)
            )
            for worktree in worktrees where worktree.worktree_of == project.repo_name {
                add(
                    worktreeResult(worktree, nowMs: nowMs),
                    haystack: repoHaystack(worktree)
                )
            }
            for tab in project.tabs {
                add(
                    tabResult(tab, project: project, nowMs: nowMs),
                    haystack: tabHaystack(tab, project: project)
                )
            }
        }

        // M72: the uniform session summaries (web, CLI and editor) bound
        // by repo path; archived rows are terminal and stay hidden (the
        // cockpit precedent, INV-15).
        for summary in payload.sessions ?? [] where summary.status != .archived && !summary.archived {
            add(
                summaryResult(summary, projects: payload.projects, nowMs: nowMs),
                haystack: summaryHaystack(summary)
            )
        }

        for artifact in artifacts {
            add(
                artifactResult(artifact),
                haystack: artifactHaystack(artifact)
            )
        }

        // The `>` commands last: the cold recents lead with your data.
        for command in PaletteCommand.allCases {
            let title = command.title(paused: paused)
            add(
                PaletteResult(
                    id: "action:\(command.rawValue)",
                    kind: .action,
                    title: truncate(title),
                    fullTitle: title,
                    subtitle: "Command",
                    glyph: "›",
                    isAlert: false,
                    explanation: nil,
                    actions: [PaletteAction(id: "run", title: "Run", isDefault: true)],
                    evidence: .command(command)
                ),
                haystack: "\(title) \(command.rawValue)"
            )
        }

        return candidates
    }

    /// T1: one repository result (the switcher's `#` kind).
    static func repoResult(_ project: ProjectWorkspace, nowMs: UInt64) -> PaletteResult {
        let failing = (project.branch_ci?.state ?? "") == "failure"
        let muted = (project.muted_until_ms ?? 0) > nowMs
        return PaletteResult(
            id: "repo:\(project.repo_name)",
            kind: .repo,
            title: truncate(project.repo_name),
            fullTitle: project.repo_name,
            subtitle: repoSubtitle(project),
            glyph: repoGlyph(
                failing: failing,
                muted: muted,
                working: project.tabs.contains { $0.status == .working }
            ),
            isAlert: failing,
            explanation: nil,
            actions: repoActions(),
            evidence: .repo(path: project.repo_path, name: project.repo_name)
        )
    }

    /// T1: one worktree result (M68) — it opens by its own path.
    static func worktreeResult(_ worktree: ProjectWorkspace, nowMs: UInt64) -> PaletteResult {
        let branch = worktree.worktree_branch ?? worktree.git_branch
        let failing = (worktree.branch_ci?.state ?? "") == "failure"
        return PaletteResult(
            id: "worktree:\(worktree.repo_path)",
            kind: .worktree,
            title: truncate(worktree.repo_name),
            fullTitle: "\(worktree.repo_name) — \(branch ?? "detached HEAD")",
            subtitle: "\(worktree.repo_path)\(branch.map { " — \($0)" } ?? "")",
            glyph: "⑂",
            isAlert: failing,
            explanation: nil,
            actions: repoActions(),
            evidence: .repo(path: worktree.repo_path, name: worktree.repo_name)
        )
    }

    /// T1/T3: one tab session result with the M69 match explanation.
    static func tabResult(_ tab: TabContextPayload, project: ProjectWorkspace, nowMs: UInt64) -> PaletteResult {
        // M69 A2: why each bound tab rides this workspace, strongest
        // signal first — the explanation rides the row (T3).
        let matchReasons = project.match_details?.first {
            $0.tab_id == tab.tab_id && $0.window_id == tab.window_id
        }?.reasons ?? []
        let evidence = CockpitSessionEvidence(
            browser: tab.browser, windowId: tab.window_id, tabId: tab.tab_id,
            tty: tab.tty, remoteHost: tab.remote_host,
            conversationId: tab.conversation_id ?? tab.url,
            platform: tab.browser, url: tab.url,
            statusText: CockpitStateDerivation.statusText(forTab: tab),
            matchReasons: matchReasons
        )
        return PaletteResult(
            id: "session:\(project.repo_name):\(tab.window_id):\(tab.tab_id)",
            kind: .session,
            title: truncate(tab.title),
            fullTitle: "\(project.repo_name): \(tab.title)",
            subtitle:
                "\(tab.browser) · \(CockpitStateDerivation.ageText(ms: tab.updated_at_ms, nowMs: nowMs) ?? "unknown age")",
            glyph: CockpitStateDerivation.glyph(forTab: tab),
            isAlert: tab.status == .needsAttention || tab.adapter_health?.state == .blind,
            explanation: matchReasons.isEmpty ? nil : matchReasons.joined(separator: "; "),
            actions: sessionActions(
                repoPath: project.repo_path, repoName: project.repo_name, hasAddress: true
            ),
            evidence: .session(
                evidence, repoPath: project.repo_path, repoName: project.repo_name
            )
        )
    }

    /// T1: one M72 session summary result (conversation-bound, so the
    /// editor/pin actions ride the bound repository when it is known).
    static func summaryResult(
        _ summary: SessionSummary, projects: [ProjectWorkspace], nowMs: UInt64
    ) -> PaletteResult {
        let title = summary.title ?? summary.conversation_id
        let repoPath = summary.repo.map { $0.isEmpty ? "" : $0 } ?? ""
        let repoName = PaletteStateDerivation.repoName(of: summary.repo, projects: projects)
        let evidence = CockpitSessionEvidence(
            conversationId: summary.conversation_id,
            platform: summary.agent_id,
            statusText: summary.status.rawValue
        )
        return PaletteResult(
            id: "session:\(summary.id)",
            kind: .session,
            title: truncate(title),
            fullTitle: "\(summary.agent_id) — \(title) (\(summary.kind.rawValue))",
            subtitle:
                "\(summary.kind.rawValue) · \(CockpitStateDerivation.ageText(ms: summary.last_activity_ms, nowMs: nowMs) ?? "unknown age")",
            glyph: CockpitStateDerivation.glyph(forSessionStatus: summary.status),
            isAlert: summary.status == .blind,
            explanation: nil,
            actions: sessionActions(
                repoPath: repoPath, repoName: repoName, hasAddress: false
            ),
            evidence: .session(evidence, repoPath: repoPath, repoName: repoName)
        )
    }

    /// T1: one artifact result (the M132 catalogue row).
    static func artifactResult(_ artifact: ArtifactSummary) -> PaletteResult {
        let repoPath = artifact.repoPath
        let hasRepo = repoPath.map { !$0.isEmpty } ?? false
        let suspicious = artifact.verdict == "suspicious" || artifact.verdict == "blocked"
        return PaletteResult(
            id: "artifact:\(artifact.id)",
            kind: .artifact,
            title: truncate(artifact.name),
            fullTitle: artifact.name,
            subtitle: [artifact.kind, artifact.state].compactMap { $0 }
                .joined(separator: " · "),
            glyph: "▣",
            isAlert: suspicious,
            explanation: nil,
            actions: hasRepo
                ? [PaletteAction(id: "editor", title: "Open in Editor", isDefault: true)]
                : [],
            evidence: .artifact(id: artifact.id, repoPath: repoPath)
        )
    }

    /// The action vocabulary; the first entry is the ⏎ default.
    static func repoActions() -> [PaletteAction] {
        [
            PaletteAction(id: "editor", title: "Open in Editor", isDefault: true),
            PaletteAction(id: "terminal", title: "Open in Terminal", isDefault: false),
            PaletteAction(id: "mute", title: "Mute for 8 Hours", isDefault: false),
        ]
    }

    /// Session actions: addressable sessions default to focus; the
    /// repository-bound actions (editor/terminal/mute/pin) ride the
    /// owning repository when the summary carries one.
    static func sessionActions(repoPath: String, repoName: String, hasAddress: Bool) -> [PaletteAction] {
        var actions: [PaletteAction] = []
        if hasAddress {
            actions.append(PaletteAction(id: "focus", title: "Focus", isDefault: true))
        }
        if !repoPath.isEmpty && !repoName.isEmpty {
            actions.append(
                PaletteAction(
                    id: "editor", title: "Open in Editor", isDefault: !hasAddress
                )
            )
            actions.append(PaletteAction(id: "terminal", title: "Open in Terminal", isDefault: false))
            actions.append(PaletteAction(id: "mute", title: "Mute for 8 Hours", isDefault: false))
            actions.append(PaletteAction(id: "pin", title: "Pin to Repository", isDefault: false))
        }
        return actions
    }

    // MARK: Haystacks

    static func repoHaystack(_ project: ProjectWorkspace) -> String {
        "\(project.repo_name) \(project.repo_path) \(project.git_branch ?? "")"
    }

    static func tabHaystack(_ tab: TabContextPayload, project: ProjectWorkspace) -> String {
        "\(project.repo_name): \(tab.title) \(tab.url) \(tab.browser) \(project.git_branch ?? "")"
    }

    static func summaryHaystack(_ summary: SessionSummary) -> String {
        "\(summary.agent_id) — \(summary.title ?? summary.conversation_id) (\(summary.kind.rawValue)) \(summary.conversation_id) \(summary.repo ?? "")"
    }

    static func artifactHaystack(_ artifact: ArtifactSummary) -> String {
        "\(artifact.name) \(artifact.kind ?? "") \(artifact.repoPath ?? "")"
    }

    // MARK: Ranking (T1 fuzzy + frecency)

    /// Ranks the scoped pool: the empty query shows the recent items
    /// (weight desc, last-selection desc, feed order); a non-empty query
    /// fuzzy-scores the haystack with the frecency weight breaking ties
    /// and lifting recent matches.
    static func rank(
        _ candidates: [PaletteCandidate], query: PaletteQuery,
        frecency: FrecencyTable, nowMs: UInt64
    ) -> [PaletteResult] {
        let pool = candidates.filter { candidate in
            switch query.scope {
            case .all: true
            case .actions: candidate.result.kind == .action
            case .sessions: candidate.result.kind == .session
            case .repos: candidate.result.kind == .repo || candidate.result.kind == .worktree
            }
        }
        if query.text.isEmpty {
            let recents = pool.sorted { lhs, rhs in
                let lhsWeight = frecency.weight(lhs.result.id, atMs: nowMs)
                let rhsWeight = frecency.weight(rhs.result.id, atMs: nowMs)
                if lhsWeight != rhsWeight {
                    return lhsWeight > rhsWeight
                }
                let lhsLast = frecency.lastSelectedMs(lhs.result.id)
                let rhsLast = frecency.lastSelectedMs(rhs.result.id)
                if lhsLast != rhsLast {
                    return lhsLast > rhsLast
                }
                return lhs.feedIndex < rhs.feedIndex
            }
            return recents.prefix(recentsLimit).map(\.result)
        }

        let loweredQuery = query.text.lowercased()
        var scored: [(candidate: PaletteCandidate, score: Int)] = []
        scored.reserveCapacity(pool.count)
        for candidate in pool {
            let lowered = candidate.haystack.lowercased()
            guard let fuzzy = FuzzyMatcher.score(query: loweredQuery, haystack: lowered) else {
                continue
            }
            let weight = frecency.weight(candidate.result.id, atMs: nowMs)
            scored.append((candidate, fuzzy + Int(weight * 60)))
        }
        scored.sort { lhs, rhs in
            if lhs.score != rhs.score {
                return lhs.score > rhs.score
            }
            let lhsTitle = lhs.candidate.result.fullTitle.lowercased()
            let rhsTitle = rhs.candidate.result.fullTitle.lowercased()
            if lhsTitle != rhsTitle {
                return lhsTitle < rhsTitle
            }
            return lhs.candidate.feedIndex < rhs.candidate.feedIndex
        }
        return scored.map(\.candidate.result)
    }

    // MARK: T2 — the quick-toggle plan (A2)

    /// Derives the ⌥⇥ plan: workspaces ordered by last activity, the
    /// focused one (or the most recent) is "current", and the target is
    /// the most recent *other* workspace — the app-switcher semantics.
    static func quickTogglePlan(payload: DashboardPayload) -> QuickTogglePlan? {
        struct Workspace {
            let name: String
            let path: String
            let activityMs: UInt64
            let tabs: [TabContextPayload]
        }
        let workspaces = payload.projects.map { project in
            Workspace(
                name: project.repo_name,
                path: project.repo_path,
                activityMs: max(
                    project.last_commit_ts.map { UInt64(max($0, 0)) * 1000 } ?? 0,
                    project.tabs.map(\.updated_at_ms).max() ?? 0
                ),
                tabs: project.tabs
            )
        }
        let ordered = workspaces.sorted { $0.activityMs > $1.activityMs }
        guard ordered.count >= 2 else { return nil }
        let currentName = ordered.first { workspace in
            workspace.tabs.contains { $0.is_focused == true }
        }?.name ?? ordered[0].name
        guard let target = ordered.first(where: { $0.name != currentName }) else {
            return nil
        }
        let byRecency = target.tabs.sorted { $0.updated_at_ms > $1.updated_at_ms }
        let browserTab = byRecency.first.map { tab in
            switchEvidence(tab)
        }
        let terminal = byRecency.first(where: { $0.tty != nil || $0.remote_host != nil })
            .map { tab in switchEvidence(tab) }
        return QuickTogglePlan(
            repoName: target.name,
            repoPath: target.path,
            browserTab: browserTab,
            terminal: terminal
        )
    }

    /// The switch evidence for one target tab (the cockpit row evidence
    /// without a match story — the plan switches, it does not explain).
    static func switchEvidence(_ tab: TabContextPayload) -> CockpitSessionEvidence {
        CockpitSessionEvidence(
            browser: tab.browser, windowId: tab.window_id, tabId: tab.tab_id,
            tty: tab.tty, remoteHost: tab.remote_host,
            conversationId: tab.conversation_id ?? tab.url,
            platform: tab.browser, url: tab.url,
            statusText: CockpitStateDerivation.statusText(forTab: tab),
            matchReasons: []
        )
    }

    // MARK: Shared vocabulary

    /// The repository name a `repo.mute`/`learning.correct` call needs:
    /// the dashboard project's name when the path matches one, the path's
    /// last component otherwise, "" when unbound.
    static func repoName(of path: String?, projects: [ProjectWorkspace]) -> String {
        guard let path, !path.isEmpty else { return "" }
        if let project = projects.first(where: { $0.repo_path == path }) {
            return project.repo_name
        }
        return path.split(separator: "/").last.map(String.init) ?? path
    }

    static func repoSubtitle(_ project: ProjectWorkspace) -> String {
        var parts = [project.repo_path]
        if let branch = project.git_branch {
            parts.append(branch)
        }
        return parts.joined(separator: " — ")
    }

    /// The repo glyph (the cockpit vocabulary, INV-05).
    static func repoGlyph(failing: Bool, muted: Bool, working: Bool) -> String {
        if failing {
            return "✗"
        }
        if muted {
            return "~"
        }
        return working ? "●" : "○"
    }
}
