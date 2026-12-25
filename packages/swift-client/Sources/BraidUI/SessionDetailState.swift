// `SessionDetailState.swift` — the session detail view's decision core
// (M95 T1/T2/T3, `docs/milestones/M95.md`).
//
// A pure derivation from the folded dashboard payload (M8), the session's
// M72 summary, the `session.timeline` read (M95 T1) and the M132 artifact
// catalogue onto everything the detail view renders: the turn timeline
// with durations and statuses (metadata only), the artifact list, the
// git/PR/CI cards, the M69 binding explanation, the honest notes section
// (M152 owns the store) and the T2 action catalogue.
//
// ADR 0020 §4: SwiftUI owns the declarative surface — this file owns none
// of it, so every rule is unit-testable off-AppKit (the `CockpitState`
// precedent, M93).
//
// Invariants this module carries:
// - INV-05: the headline is truncated (≤ 38 chars) with the full text
//   kept for the tooltip, detail and VoiceOver.
// - INV-15: every state is honest — unknown ids render absence, the
//   notes section never fabricates content, a full ring says so.
// - M24: the clock rides the call (`nowMs` decides ages, never `Date()`).
// - A1: every fact comes from the protocol surface — the derivation
//   invents nothing.

import BraidClient
import Foundation

/// The detail view's T2 action catalogue (stable ids the view model
/// dispatches on; the copy is stable English until the Swift i18n
/// surface joins the M121 pipeline — the M92 precedent).
public enum SessionDetailActionId: String, CaseIterable, Sendable, Equatable {
    /// ⏎ Focus the session (tab or terminal).
    case focus
    /// Open the bound repository in the favorite editor.
    case editor
    /// Open the bound repository in a terminal.
    case terminal
    /// Create the isolated M68 worktree for the session's branch.
    case worktree
    /// Apply the newest artifact into an isolated worktree (M140 dry-run
    /// first: the plan is one confirm away — INV-12).
    case applyArtifact
    /// Mute the bound repository for 8 hours.
    case mute
    /// Archive the session (M72 T4, terminal).
    case archive
    /// Copy the M145 context pack of the bound repository.
    case copyPack

    /// The action copy (stable English, M121 gap).
    public var title: String {
        switch self {
        case .focus: "Focus session"
        case .editor: "Open in editor"
        case .terminal: "Open in terminal"
        case .worktree: "Create worktree"
        case .applyArtifact: "Apply artifact (dry run)"
        case .mute: "Mute repository 8h"
        case .archive: "Archive session"
        case .copyPack: "Copy context pack"
        }
    }

    /// A2: every action reads meaningfully over VoiceOver.
    public var accessibilityLabel: String { title }
}

/// One timeline row (T1): the turn's identity, duration and honest
/// status word (`working` for the in-flight streak, `completed` for the
/// ring) — metadata only (T4: never conversation content).
public struct SessionDetailTurnRow: Identifiable, Equatable, Sendable {
    /// The stable M40 turn id.
    public let id: String
    /// The formatted duration ("1m 14s"), `nil` while working.
    public let durationText: String?
    /// `working` | `completed` (the honest status word).
    public let status: String
    /// The formatted stamp ("14:32" relative to the injected clock).
    public let whenText: String
    /// The epoch-ms the row renders (tests pin the formatting source).
    public let atMs: UInt64
    /// True for the alert-worthy glyph (a working turn renders live).
    public let isLive: Bool
}

/// One artifact row (the M132 catalogue facts the list renders).
public struct SessionDetailArtifactRow: Identifiable, Equatable, Sendable {
    public let id: String
    /// The truncated artifact name (INV-05).
    public let title: String
    /// The full name the tooltip and VoiceOver carry (INV-05).
    public let fullTitle: String
    /// The kind word + the honest state (M131 lifecycle).
    public let detail: String
}

/// The git card: branch, the working-tree diff summary and the last
/// commit — the workspace facts the existing API serves (A1).
public struct SessionDetailGitCard: Equatable, Sendable {
    public let branch: String?
    /// The diff summary line ("3 files changed") from the workspace's
    /// dirty count — the established cockpit grammar (DetailPane parity).
    public let diffSummary: String?
    public let lastCommitLine: String?
    /// The M68 worktree facts, when the session rides a linked worktree.
    public let worktreeLine: String?
}

/// The PR card (M76 payload): the open PR or honest absence.
public struct SessionDetailPRCard: Equatable, Sendable {
    public let badge: String
    public let title: String
    public let reviewLine: String?
}

/// The CI card (M75 payload): the branch status or honest absence.
public struct SessionDetailCICard: Equatable, Sendable {
    public let line: String
    /// True when the status is a failure (coral tint).
    public let isFailure: Bool
}

/// The notes section (T1's "notes"): honest absence until the M152 store
/// lands — the derivation never fabricates note content (INV-15).
public struct SessionDetailNotesSection: Equatable, Sendable {
    /// The honest copy ("Notes are served by the M152 store — read them with `braid notes list --session <id>` until the detail section consumes note.list").
    public let placeholder: String
}

/// The T4 empty/honest states the view renders one at a time.
public enum SessionDetailEmptyState: Equatable, Sendable {
    /// No live daemon session; the failure reason when known.
    case disconnected(String?)
    /// The requested session id is unknown (honest absence, INV-15).
    case unknownSession
    /// The detail renders.
    case populated
}

public extension SessionDetailEmptyState {
    /// M125 T1 (`docs/milestones/M125.md`): the primary remedy this state
    /// carries. A dropped session reconnects; an unknown session id is an
    /// honest absence with no in-surface fix (the states-catalogue link is
    /// the remedy — A2: never a dead end).
    var remedy: StateRemedy {
        switch self {
        case .disconnected:
            return .reconnect
        case .unknownSession:
            return .docsLinkOnly
        case .populated:
            return .docsLinkOnly
        }
    }
}

/// Everything one session detail view renders for one dashboard state.
public struct SessionDetailState: Equatable, Sendable {
    /// The untruncated headline (INV-05's full text).
    public let headline: String
    /// The truncated title (INV-05).
    public let title: String
    /// The honest status word (INV-15).
    public let statusText: String
    /// The kind + agent line ("web · brave").
    public let kindLine: String
    /// The conversation identity line.
    public let conversationLine: String
    /// The start/last-activity ages ("started 4h ago · active 2m ago").
    public let ageLine: String
    /// The M69 binding explanation, strongest signal first.
    public let bindingReasons: [String]
    public let gitCard: SessionDetailGitCard?
    public let prCard: SessionDetailPRCard?
    public let ciCard: SessionDetailCICard?
    public let artifactRows: [SessionDetailArtifactRow]
    /// The in-flight turn, when the session is mid-streak.
    public let openTurn: SessionDetailTurnRow?
    /// The completed-turn page (newest first, windowed).
    public let timeline: [SessionDetailTurnRow]
    /// How many completed turns the ring holds beyond the rendered page.
    public let olderTurnCount: Int
    /// The honest "oldest turns pruned" note when the ring is at cap.
    public let ringNote: String?
    public let notes: SessionDetailNotesSection
    /// The T2 actions that have a real seam behind them for this session.
    public let actions: [SessionDetailActionId]
    public let emptyState: SessionDetailEmptyState
    /// The T3 deep link addressing this session (`braid://session/<id>`).
    public let deepLink: String
    /// The sentence VoiceOver reads for the view (A2).
    public let accessibilityLabel: String

    /// The A2 render window: the newest completed turns the list renders
    /// (the derivation stays O(window), never O(history)).
    public static let timelineWindow = 40

    /// The row the ⏎ action resolves (the newest live/last row).
    public var latestTurnRow: SessionDetailTurnRow? {
        openTurn ?? timeline.first
    }
}

/// The M95 T3 deep link grammar (`braid://session/<id>`): the session
/// route the detail window opens on. The full scheme surface (all
/// routes, App Intents, registration order) stays with M99 — this is the
/// session route only.
public enum SessionDeepLink: Equatable, Sendable {
    /// The parsed session id.
    case session(id: String)

    /// Parses one URL: `braid://session/<id>` (percent-decoded id).
    /// `nil` for any other host — never a guessed route (INV-15).
    public static func parse(_ raw: String) -> SessionDeepLink? {
        guard let url = URL(string: raw), url.scheme?.lowercased() == "braid",
            url.host?.lowercased() == "session" else {
            return nil
        }
        let path = url.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        // The id may also ride the host (`braid://session/web%3Abrave...`)
        // when the app hands over a URL without a path component.
        var id = path.isEmpty ? url.lastPathComponent : path
        if id.isEmpty {
            return nil
        }
        id = id.removingPercentEncoding ?? id
        return .session(id: id)
    }

    /// Builds the canonical link for one session id.
    public static func make(id: String) -> String {
        let encoded = id.addingPercentEncoding(
            withAllowedCharacters: CharacterSet(charactersIn: "/#").inverted
        ) ?? id
        return "braid://session/\(encoded)"
    }
}

/// The derivation entry point (the single call every state change funnels
/// through, the `PaletteStateDerivation` shape).
public enum SessionDetailDerivation {
    /// The derive inputs: everything comes from the protocol surface.
    ///
    /// - Parameters:
    ///   - session: the M72 summary of the requested session (`nil` =
    ///     honest absence).
    ///   - workspace: the bound repository's workspace facts, when known.
    ///   - artifacts: the session's/repo's artifacts (the M132 page).
    ///   - timeline: the `session.timeline` read (`nil` = not loaded yet —
    ///     the honest "timeline loading" is the empty ring).
    ///   - bindingReasons: the M69 match explanation the cockpit row
    ///     already carries (the payload's own reasons, strongest first —
    ///     the join the `CockpitSessionEvidence` facts ride).
    ///   - nowMs: the injected clock.
    public static func derive(
        sessionId: String,
        session: SessionSummary?,
        workspace: ProjectWorkspace?,
        artifacts: [ArtifactSummary],
        timeline: SessionTimelineResult?,
        bindingReasons: [String],
        nowMs: UInt64
    ) -> SessionDetailState {
        guard let session else {
            return SessionDetailState(
                headline: "Session not found",
                title: "Session not found",
                statusText: "unknown",
                kindLine: "",
                conversationLine: sessionId,
                ageLine: "",
                bindingReasons: [],
                gitCard: nil,
                prCard: nil,
                ciCard: nil,
                artifactRows: [],
                openTurn: nil,
                timeline: [],
                olderTurnCount: 0,
                ringNote: nil,
                notes: SessionDetailNotesSection(placeholder: SessionDetailDerivation.notesPlaceholder),
                actions: [],
                emptyState: .unknownSession,
                deepLink: SessionDeepLink.make(id: sessionId),
                accessibilityLabel: "Session \(sessionId) is not tracked by the daemon"
            )
        }
        let title = session.title ?? session.conversation_id
        let kindWord = switch session.kind {
        case .web: "web"
        case .cli: "cli"
        case .editor: "editor"
        }
        let statusWord = switch session.status {
        case .live: "live"
        case .stale: "stale"
        case .unknown: "unknown"
        case .blind: "blind"
        case .archived: "archived"
        }

        // The binding explanation (T1) rides the caller's cockpit-row
        // evidence — the payload's own M69 reasons, never a re-derived
        // guess (the workspace's match_details are per-tab; the cockpit
        // already joined them to the session row).

        let gitCard = workspace.map { workspace in
            SessionDetailGitCard(
                branch: workspace.git_branch,
                diffSummary: workspace.dirty_files.map { count in
                    count == 1 ? "1 file changed" : "\(count) files changed"
                },
                lastCommitLine: workspace.last_commit_msg.map { message in
                    let short = workspace.last_commit_sha.map {
                        String($0.prefix(7)) + " "
                    } ?? ""
                    return short + message
                },
                worktreeLine: workspace.worktree_of.map { parent in
                    "linked worktree of \(parent)"
                }
            )
        }
        let prCard = workspace?.pull_request.map { pr in
            SessionDetailPRCard(
                badge: "#\(pr.number)",
                title: pr.title,
                reviewLine: pr.review_decision.isEmpty ? nil : pr.review_decision
            )
        }
        let ciCard = workspace?.branch_ci.map { ci in
            SessionDetailCICard(
                line: "CI \(ci.state) on \(ci.branch)",
                isFailure: ci.state == "failure"
            )
        }

        let artifactRows = artifacts.map { artifact in
            let kind = artifact.kind ?? "artifact"
            let state = artifact.state ?? "stored"
            return SessionDetailArtifactRow(
                id: artifact.id,
                title: SessionDetailDerivation.truncate(artifact.name, to: 38),
                fullTitle: artifact.name,
                detail: "\(kind) · \(state)"
            )
        }

        // The timeline (T1): durations and statuses, newest first for the
        // view, windowed so derivation stays O(window) (A2).
        let openTurn = timeline?.open_turn.map { turn in
            SessionDetailDerivation.turnRow(
                turnId: turn.turn_id, atMs: turn.at_ms,
                durationMs: turn.duration_ms, status: turn.status,
                nowMs: nowMs
            )
        }
        let allCompleted = (timeline?.turns ?? []).reversed()
        let window = Array(allCompleted.prefix(SessionDetail.timelineWindow))
        let timelineRows = window.map { turn in
            SessionDetailDerivation.turnRow(
                turnId: turn.turn_id, atMs: turn.at_ms,
                durationMs: turn.duration_ms, status: turn.status,
                nowMs: nowMs
            )
        }
        let olderTurnCount = allCompleted.count - timelineRows.count
        let ringNote: String?
        if let cap = timeline?.ring_cap, let served = timeline?.turns.count,
            served >= Int(cap) {
            ringNote = "the oldest turns are pruned at the \(cap)-turn ring (INV-13)"
        } else {
            ringNote = nil
        }

        // The T2 actions ride the real seams; an action without its seam
        // is absent, never a dead button (INV-15). The bound repository
        // drives editor/terminal/worktree/mute/copy-pack; the artifact
        // apply needs a captured artifact; archive always rides.
        var actions: [SessionDetailActionId] = []
        actions.append(.focus)
        if workspace != nil {
            actions.append(contentsOf: [.editor, .terminal, .worktree, .mute, .copyPack])
        }
        if !artifacts.isEmpty {
            actions.append(.applyArtifact)
        }
        if !session.archived {
            actions.append(.archive)
        }

        let ageLine = SessionDetailDerivation.ageLine(
            startedAtMs: session.started_at_ms,
            lastActivityMs: session.last_activity_ms,
            nowMs: nowMs
        )

        let deepLink = SessionDeepLink.make(id: session.id)
        return SessionDetailState(
            headline: title,
            title: SessionDetailDerivation.truncate(title, to: 38),
            statusText: statusWord,
            kindLine: "\(kindWord) · \(session.agent_id)",
            conversationLine: session.conversation_id,
            ageLine: ageLine,
            bindingReasons: bindingReasons,
            gitCard: gitCard,
            prCard: prCard,
            ciCard: ciCard,
            artifactRows: artifactRows,
            openTurn: openTurn,
            timeline: timelineRows,
            olderTurnCount: olderTurnCount,
            ringNote: ringNote,
            notes: SessionDetailNotesSection(placeholder: SessionDetailDerivation.notesPlaceholder),
            actions: actions,
            emptyState: .populated,
            deepLink: deepLink,
            accessibilityLabel: SessionDetailDerivation.accessibilityLabel(
                title: title, status: statusWord, kind: kindWord,
                turns: allCompleted.count, artifacts: artifactRows.count
            )
        )
    }

    /// The honest notes placeholder (M152 owns the store).
    public static let notesPlaceholder = "Notes are served by the M152 store — read them with `braid notes list --session <id>` until the detail section consumes note.list"

    /// INV-05: truncate to `limit` characters with an ellipsis.
    static func truncate(_ text: String, to limit: Int) -> String {
        guard text.count > limit else { return text }
        let prefix = String(text.prefix(limit - 1))
        return prefix + "…"
    }

    /// One timeline row (durations formatted, statuses verbatim).
    static func turnRow(
        turnId: String, atMs: UInt64, durationMs: UInt64?, status: String, nowMs: UInt64
    ) -> SessionDetailTurnRow {
        SessionDetailTurnRow(
            id: turnId,
            durationText: durationMs.map(SessionDetailDerivation.formatDuration),
            status: status,
            whenText: SessionDetailDerivation.formatStamp(atMs, relativeTo: nowMs),
            atMs: atMs,
            isLive: status == "working"
        )
    }

    /// The duration formatter ("45s", "1m 14s", "1h 03m").
    static func formatDuration(_ ms: UInt64) -> String {
        let seconds = ms / 1_000
        if seconds < 60 {
            return "\(seconds)s"
        }
        let minutes = seconds / 60
        if minutes < 60 {
            return "\(minutes)m \(seconds % 60)s"
        }
        return String(format: "%dh %02dm", minutes / 60, minutes % 60)
    }

    /// The stamp formatter: the clock time for today, the age otherwise.
    static func formatStamp(_ atMs: UInt64, relativeTo nowMs: UInt64) -> String {
        let age = nowMs > atMs ? nowMs - atMs : 0
        if age < 60_000 {
            return "just now"
        }
        if age < 3_600_000 {
            return "\(age / 60_000)m ago"
        }
        if age < 86_400_000 {
            return "\(age / 3_600_000)h ago"
        }
        return "\(age / 86_400_000)d ago"
    }

    /// The start/last-activity line ("started 4h ago · active 2m ago").
    static func ageLine(startedAtMs: UInt64, lastActivityMs: UInt64, nowMs: UInt64) -> String {
        let started = formatStamp(startedAtMs, relativeTo: nowMs)
        let active = formatStamp(lastActivityMs, relativeTo: nowMs)
        return "started \(started) · active \(active)"
    }

    /// A2: the sentence VoiceOver reads for the view.
    static func accessibilityLabel(
        title: String, status: String, kind: String, turns: Int, artifacts: Int
    ) -> String {
        let turnWord = turns == 1 ? "turn" : "turns"
        let artifactWord = artifacts == 1 ? "artifact" : "artifacts"
        return
            "Session \(title), \(status), \(kind), \(turns) completed \(turnWord), \(artifacts) \(artifactWord)"
    }
}
