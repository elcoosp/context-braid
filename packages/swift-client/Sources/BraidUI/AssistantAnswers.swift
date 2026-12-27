// `AssistantAnswers.swift` — the M200 T2 App Intents tuning core
// (`docs/milestones/M200.md` T2: "App Intents entities/queries tuned for
// Siri/Shortcuts/Spotlight intelligence; privacy filters").
//
// Two sans-UI halves, both pinned by `AssistantAnswersTests.swift` and
// consumed by the app's `BraidIntents.swift`:
//
// 1. `AssistantPrivacyFilter` — the privacy filter the assistant surfaces
//    run their answers through. The daemon-owned
//    `privacy.spotlight_indexing` gate (M100 T3, defaults **off**) governs
//    every surface that hands session titles to the system: the M100
//    CoreSpotlight indexer already deletes its donations on the disable
//    path, but the M99 AppIntents entity queries served titles
//    unconditionally — the filter closes that gap by substituting the
//    honest id-only placeholder while the gate is off. Dialog answers stay
//    metadata-only by construction in both gate states (INV-15's honest
//    states, INV-11's untrusted-content rule — counts, repo names and
//    branches, never tab titles, URLs or snippets).
//
// 2. `RepoStatusAnswer` / `AssistantAnswers` — the per-repository status
//    derivation the M200 `RepoStatusIntent` (and any future assistant
//    surface) renders: the M99 `AgentStatusSummary` semantics taken one
//    level down (attention is alert-only-when-not-muted, INV-15), so a
//    Siri question about one repository answers from the same fixture
//    rules the Raycast AI tools answer fleet questions with.

import BraidClient
import Foundation

/// The privacy filter the assistant-facing surfaces consult before they
/// expose anything the system (Spotlight, Siri, Shortcuts) could retain.
public struct AssistantPrivacyFilter: Equatable, Sendable {
    /// The daemon-owned `privacy.spotlight_indexing` gate (M100 T3):
    /// `nil` (an older daemon) reads as off — never guess permission.
    public let spotlightIndexing: Bool?

    public init(spotlightIndexing: Bool?) {
        self.spotlightIndexing = spotlightIndexing
    }

    /// The gate in boolean form: opt-in only, an absent value is off.
    public var allowsTitles: Bool {
        spotlightIndexing == true
    }

    /// The entity display title a session may carry on the assistant
    /// surfaces. Gate on → the reporter title; gate off → the honest
    /// id-only placeholder (the conversation title never leaves the app).
    public func entityDisplayTitle(sessionId: String, title: String?) -> String {
        guard allowsTitles, let title, !title.isEmpty else {
            return entityIdPlaceholder(sessionId: sessionId)
        }
        return title
    }

    /// The id-only placeholder (`session <id>` — metadata, not content).
    public func entityIdPlaceholder(sessionId: String) -> String {
        "session \(sessionId)"
    }
}

/// One repository's assistant-facing status answer (metadata only).
public struct RepoStatusAnswer: Equatable, Sendable {
    /// The repository name (the daemon's discovery name).
    public let repoName: String
    /// The checked-out branch.
    public let branch: String
    /// The M72 sessions bound to this repository that are `.live`.
    public let liveSessions: Int
    /// The tabs currently `working`.
    public let workingAgents: Int
    /// The tabs currently `needsAttention`.
    public let attentionAgents: Int
    /// The dirty file count.
    public let dirtyFiles: Int
    /// Whether the mute window covers `nowMs` (a silenced repo says so).
    public let muted: Bool
    /// M99 semantics: alert-only-when-not-muted (INV-15).
    public let needsAttention: Bool

    public init(
        repoName: String,
        branch: String,
        liveSessions: Int,
        workingAgents: Int,
        attentionAgents: Int,
        dirtyFiles: Int,
        muted: Bool,
        needsAttention: Bool
    ) {
        self.repoName = repoName
        self.branch = branch
        self.liveSessions = liveSessions
        self.workingAgents = workingAgents
        self.attentionAgents = attentionAgents
        self.dirtyFiles = dirtyFiles
        self.muted = muted
        self.needsAttention = needsAttention
    }
}

/// The per-repository derivations over one folded dashboard snapshot.
public enum AssistantAnswers {
    /// Derives the answer for one repository; `nil` when the dashboard does
    /// not track the name (the honest "unknown repository" answer, never a
    /// guess).
    public static func repoAnswer(
        name: String,
        payload: DashboardPayload,
        nowMs: UInt64
    ) -> RepoStatusAnswer? {
        guard let project = payload.projects.first(where: { $0.repo_name == name }) else {
            return nil
        }
        return derive(project: project, payload: payload, nowMs: nowMs)
    }

    /// Derives the answer for every tracked repository (dashboard order).
    public static func derive(payload: DashboardPayload, nowMs: UInt64) -> [RepoStatusAnswer] {
        payload.projects.map { derive(project: $0, payload: payload, nowMs: nowMs) }
    }

    private static func derive(
        project: ProjectWorkspace,
        payload: DashboardPayload,
        nowMs: UInt64
    ) -> RepoStatusAnswer {
        var working = 0
        var attention = 0
        for tab in project.tabs {
            if tab.status == .working {
                working += 1
            } else if tab.status == .needsAttention {
                attention += 1
            }
        }
        let liveSessions = (payload.sessions ?? []).filter { session in
            !session.archived && session.status == .live && session.repo == project.repo_name
        }.count
        let mutedUntil = project.muted_until_ms
        let muted = mutedUntil.map { $0 > nowMs } ?? false
        return RepoStatusAnswer(
            repoName: project.repo_name,
            // The Swift twin keeps the additive fields optional (older
            // daemons omit them); the answer coalesces to the honest zero.
            branch: project.git_branch ?? "",
            liveSessions: liveSessions,
            workingAgents: working,
            attentionAgents: attention,
            dirtyFiles: project.dirty_files ?? 0,
            muted: muted,
            needsAttention: project.has_alert && !muted
        )
    }
}
