// `URLActions.swift` — the M99 T1 full `braid://` grammar
// (`docs/milestones/M99.md`): one parser for every route the scheme
// serves — focus/open/mute/jump/cycle (the M99 action routes),
// session (the M95 grammar, unchanged) and settings (the M96 grammar,
// unchanged).
//
// The grammar is strict, because the scheme is the app's untrusted
// input: any web page, document or other app may fire a `braid://` URL
// at the handler (INV-11: untrusted content is data). `parse` answers
// `nil` for anything that is not exactly a route below — never a
// guessed route (INV-15) — and every accepted target is bounded
// (512 decoded bytes) and free of control, bidi-format and replacement
// scalars. Whether an accepted action still needs a confirmation
// dialog is T1's `requiresConfirmation` classification: routes that
// mutate state or launch processes (open/mute/artifact) are confirmed;
// window hand-offs and in-app navigation are not.

import BraidClient
import Foundation

/// The routes of the `braid://` scheme. `parse` is the single entry
/// point; `link` is the inverse (the canonical URL for one action).
public enum BraidURLAction: Equatable, Sendable {
    /// `braid://focus/<repo-name>` — hand focus to the repository's
    /// bound agent tab, or its editor window when no tab is live.
    case focusRepo(name: String)
    /// `braid://open/<abs-path>` — open the repository in the favorite
    /// editor (`repo.open`; the daemon validates the path, M66 T3).
    case openRepo(path: String)
    /// `braid://mute/<repo-name>` — arm the 8 h mute window
    /// (`repo.mute`).
    case muteRepo(name: String)
    /// `braid://jump` — jump to the next agent alert (the v1 line the
    /// Raycast `jump-alert` verb and the M98 hotkey send).
    case jumpToAlert
    /// `braid://cycle` — cycle the active project's windows (the v1
    /// `cycle_project` line).
    case cycleProject
    /// `braid://session/<id>` — the M95 session route.
    case session(id: String)
    /// `braid://settings/<pane>` — the M96 settings route.
    case settings(pane: SettingsPane)
    /// `braid://artifact/<id>` — open the repository an artifact was
    /// captured from (the strongest "open" the app surfaces today; the
    /// dedicated artifact inbox is M139's row).
    case artifact(id: String)

    /// The decoded-target bound (INV-13: every input is size-bounded).
    public static let maxTargetBytes = 512

    /// Every host word the scheme answers (the A2 rejection vocabulary).
    public static let routeHosts: [String] = [
        "focus", "open", "mute", "jump", "cycle", "session", "settings", "artifact",
    ]

    /// Parses one URL string. `nil` for anything that is not one of the
    /// routes above — unknown hosts, empty or oversized targets,
    /// control characters, `..` traversal and relative paths never
    /// parse (A2).
    public static func parse(_ raw: String) -> BraidURLAction? {
        guard let url = URL(string: raw), url.scheme?.lowercased() == "braid",
            let host = url.host?.lowercased()
        else { return nil }
        // The target rides the path (`braid://focus/repo` → "/repo");
        // leading/trailing slashes are separators, not content.
        var target = url.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        if target.isEmpty { target = url.lastPathComponent }
        if !target.isEmpty {
            target = target.removingPercentEncoding ?? target
            guard validCommon(target) else { return nil }
        }
        switch host {
        case "focus":
            guard validName(target) else { return nil }
            return .focusRepo(name: target)
        case "mute":
            guard validName(target) else { return nil }
            return .muteRepo(name: target)
        case "open":
            // Absolute paths arrive with the URL's own leading slash plus
            // the path's (`braid://open//<path>`); a `~`-rooted path keeps
            // its single slash (`braid://open/~/<path>`).
            var openPath = url.path
            if openPath.hasPrefix("//") {
                while openPath.hasPrefix("//") { openPath.removeFirst() }
            } else if openPath.hasPrefix("/~") {
                openPath.removeFirst()
            } else {
                return nil
            }
            guard validPath(openPath) else { return nil }
            return .openRepo(path: openPath)
        case "artifact":
            guard validArtifactId(target) else { return nil }
            return .artifact(id: target)
        case "jump":
            guard target.isEmpty else { return nil }
            return .jumpToAlert
        case "cycle":
            guard target.isEmpty else { return nil }
            return .cycleProject
        case "session":
            // The M95 grammar stays the one session-route parser; the
            // M99 entry point only adds its own hygiene gate on top.
            guard let link = SessionDeepLink.parse(raw), case let .session(id) = link,
                validCommon(id)
            else { return nil }
            return .session(id: id)
        case "settings":
            // The M96 grammar stays the one settings-route parser.
            guard let link = SettingsDeepLink.parse(raw),
                case let .settings(pane) = link
            else { return nil }
            return .settings(pane: pane)
        default:
            return nil
        }
    }

    /// T1: does this route need a confirmation dialog when it arrives
    /// from an untrusted source (a URL, not a Shortcuts intent the user
    /// authored)? `open`/`artifact` launch processes and `mute` mutates
    /// daemon policy; focus-class routes and in-app navigation do not.
    public var requiresConfirmation: Bool {
        switch self {
        case .openRepo, .muteRepo, .artifact:
            return true
        case .focusRepo, .jumpToAlert, .cycleProject, .session, .settings:
            return false
        }
    }

    /// The canonical link for one action — the inverse of `parse`.
    public var link: String? {
        switch self {
        case let .focusRepo(name):
            return Self.encoded("braid://focus/", target: name)
        case let .openRepo(path):
            return "braid://open/" + Self.encodePath(path)
        case let .muteRepo(name):
            return Self.encoded("braid://mute/", target: name)
        case .jumpToAlert:
            return "braid://jump"
        case .cycleProject:
            return "braid://cycle"
        case let .session(id):
            return SessionDeepLink.make(id: id)
        case let .settings(pane):
            return SettingsDeepLink.make(pane: pane)
        case let .artifact(id):
            return Self.encoded("braid://artifact/", target: id)
        }
    }

    // MARK: Validation (A2)

    /// The checks every decoded target must pass: bounded (512 bytes),
    /// free of control characters (newlines included), bidi-format
    /// scalars (invisible reordering, INV-11) and the U+FFFD
    /// replacement character (an undecodable byte sequence is input the
    /// handler refuses, not guesses about).
    private static func validCommon(_ target: String) -> Bool {
        guard !target.isEmpty, target.utf8.count <= maxTargetBytes else { return false }
        for scalar in target.unicodeScalars {
            if CharacterSet.controlCharacters.contains(scalar) { return false }
            if scalar == "\u{FFFD}" { return false }
            if scalar.properties.generalCategory == .format { return false }
        }
        return true
    }

    /// Repository names carry no path and are never dot segments.
    private static func validName(_ target: String) -> Bool {
        guard validCommon(target), !target.contains("/") else { return false }
        return target != "." && target != ".."
    }

    /// Repository paths are absolute POSIX paths or `~`-rooted ones the
    /// daemon's scan produces; `..` segments never parse (the daemon
    /// validates the real path on `repo.open` — this is the grammar's
    /// honest first line of defense, not the last one).
    private static func validPath(_ path: String) -> Bool {
        guard validCommon(path), path.hasPrefix("/") || path.hasPrefix("~") else {
            return false
        }
        return !path.split(separator: "/").contains("..")
    }

    /// Artifact ids are the M131 generated `art-<sha12>-<slug>` shapes:
    /// letters, digits and `-_.` only.
    private static func validArtifactId(_ target: String) -> Bool {
        guard validCommon(target) else { return false }
        let allowed = CharacterSet(
            charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_."
        )
        return allowed.isSuperset(of: CharacterSet(charactersIn: target))
    }

    // MARK: Builders

    /// Percent-encodes one name/id target for the path (spaces and
    /// slashes included, so the built URL always reparses).
    private static func encoded(_ prefix: String, target: String) -> String {
        prefix + encodeName(target)
    }

    /// One name/id segment: `/` never survives encoding (a name with a
    /// slash is not a name the grammar accepts anyway).
    private static func encodeName(_ target: String) -> String {
        target.addingPercentEncoding(
            withAllowedCharacters: CharacterSet.urlPathAllowed.subtracting(
                CharacterSet(charactersIn: "/")
            )
        ) ?? target
    }

    /// One absolute path: `/` is structure (kept raw), everything else
    /// the path-allowed set encodes.
    private static func encodePath(_ path: String) -> String {
        path.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? path
    }
}

/// The M99 execution seam: one resolved URL action rides the client the
/// caller owns — the URL router (the app's `onOpenURL`) and the App
/// Intents (`BraidIntents.swift`) share this exact surface, so a
/// `braid://focus/...` link and the Focus Repo Shortcuts intent hit the
/// same daemon calls. Window/scene routes stay with the app: they own
/// the windows, not the client.
public extension BraidSessionClient {
    /// Executes one resolved URL action over this client.
    ///
    /// - Parameter socketPath: the run-dir socket the v1 sidecar lines
    ///   (`jump_next_alert` / `cycle_project`) ride.
    func perform(_ resolved: ResolvedURLAction, socketPath: String) async throws {
        switch resolved {
        case let .focusTab(browser, windowId, tabId):
            // The profile is omitted when the tab carried none: the
            // daemon's `default_profile_id` applies (M46 T1) — the same
            // rule the cockpit's focus uses.
            try await focusTab(
                browser: browser, profileId: nil, windowId: windowId, tabId: tabId
            )
        case let .openEditor(path):
            try await openRepo(path: path, target: .editor)
        case let .muteRepo(name):
            _ = try await muteRepo(name: name, durationMs: 8 * 60 * 60 * 1000)
        case .jumpToAlert:
            try await jumpToNextAlert(socketPath: socketPath)
        case .cycleProject:
            try await cycleProject(socketPath: socketPath)
        case .openSession, .openSettings:
            break // the app's window/scene handlers own these routes
        case let .unknownRepository(name):
            throw BraidClientError.transport(
                "the URL named an unknown repository `\(name)`"
            )
        case let .unknownArtifact(id):
            throw BraidClientError.transport("the URL named an unknown artifact `\(id)`")
        case let .unassignedArtifact(id):
            throw BraidClientError.transport(
                "the artifact `\(id)` has no repository to open"
            )
        }
    }
}

/// The M99 T2 status summary (`Get Agent Status`): the honest counts
/// the intent's dialog renders, derived from the folded dashboard.
/// Attention is alert-only-when-not-muted — a silenced alert is not
/// attention (INV-15).
public struct AgentStatusSummary: Equatable, Sendable {
    /// The repositories the daemon tracks.
    public let repoCount: Int
    /// The M72 sessions on the dashboard.
    public let sessionCount: Int
    /// The sessions in the `.live` state.
    public let liveCount: Int
    /// The workspaces with an unrested, unmuted alert.
    public let attentionCount: Int

    /// Derives the summary from one dashboard snapshot.
    public static func derive(
        payload: DashboardPayload,
        nowMs: UInt64
    ) -> AgentStatusSummary {
        let sessions = payload.sessions ?? []
        return AgentStatusSummary(
            repoCount: payload.projects.count,
            sessionCount: sessions.count,
            liveCount: sessions.filter { $0.status == .live }.count,
            attentionCount: payload.projects.filter { project in
                guard project.has_alert else { return false }
                if let mutedUntil = project.muted_until_ms {
                    return mutedUntil <= nowMs
                }
                return true
            }.count
        )
    }
}

/// One resolved URL action: the concrete daemon/UI seam the app
/// executes (`URLActionRouter`'s whole job — no decisions there, so
/// the app stays as thin as the M98 hotkey dispatch). Everything the
/// resolver needs is data the client already serves.
public enum ResolvedURLAction: Equatable, Sendable {
    /// `tab.focus` on the repository's live agent tab.
    case focusTab(browser: String, windowId: Int64, tabId: Int64)
    /// `repo.open` in the favorite editor (the daemon validates the path).
    case openEditor(path: String)
    /// `repo.mute` — arm the 8 h window.
    case muteRepo(name: String)
    /// The v1 `jump_next_alert` line.
    case jumpToAlert
    /// The v1 `cycle_project` line.
    case cycleProject
    /// Open the session detail window on the id (the M95 route).
    case openSession(id: String)
    /// Open the settings window on the pane (the M96 route).
    case openSettings(pane: SettingsPane)
    /// Honest failures (INV-15): the URL named something the daemon
    /// does not track, or an artifact with no repository to open.
    case unknownRepository(name: String)
    case unknownArtifact(id: String)
    case unassignedArtifact(id: String)
}

/// The M99 resolver: pure decision over the parsed action and the data
/// the client serves — the off-AppKit core the app's router executes.
public enum BraidURLActionResolver {
    /// Resolves one parsed action.
    ///
    /// - Parameters:
    ///   - action: the parsed `braid://` action.
    ///   - payload: the folded dashboard (`dashboard.get`).
    ///   - artifacts: the M132 catalogue (`artifact.list`).
    public static func resolve(
        _ action: BraidURLAction,
        payload: DashboardPayload,
        artifacts: [ArtifactSummary]
    ) -> ResolvedURLAction {
        switch action {
        case let .focusRepo(name):
            guard let workspace = payload.projects.first(where: { $0.repo_name == name }) else {
                return .unknownRepository(name: name)
            }
            // The focused tab wins, then the most recently updated —
            // the same honest "the tab the agent is working in" the
            // cockpit's outline shows.
            let tab = workspace.tabs.first { $0.is_focused == true }
                ?? workspace.tabs.max { $0.updated_at_ms < $1.updated_at_ms }
            if let tab {
                return .focusTab(browser: tab.browser, windowId: tab.window_id, tabId: tab.tab_id)
            }
            return .openEditor(path: workspace.repo_path)
        case let .openRepo(path):
            return .openEditor(path: path)
        case let .muteRepo(name):
            return .muteRepo(name: name)
        case .jumpToAlert:
            return .jumpToAlert
        case .cycleProject:
            return .cycleProject
        case let .session(id):
            return .openSession(id: id)
        case let .settings(pane):
            return .openSettings(pane: pane)
        case let .artifact(id):
            guard let artifact = artifacts.first(where: { $0.id == id }) else {
                return .unknownArtifact(id: id)
            }
            guard let repoPath = artifact.repoPath else {
                return .unassignedArtifact(id: id)
            }
            return .openEditor(path: repoPath)
        }
    }
}
