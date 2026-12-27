// `BraidIntents.swift` — the M99 T2 App Intents surface
// (`docs/milestones/M99.md`): Focus Repo, Jump to Next Alert, Mute
// Repo, Get Agent Status, Open Artifact and Pause — the intents that
// make ContextBraid scriptable from Shortcuts, Spotlight and Siri.
//
// M200 (`docs/milestones/M200.md` T2) tunes the entities/queries for the
// intelligence surfaces and adds the privacy filters: the entity queries
// run through `AssistantPrivacyFilter` (`BraidUI/AssistantAnswers.swift`),
// so the daemon-owned `privacy.spotlight_indexing` gate (M100, defaults
// off) governs the session titles the picker and Spotlight see — the gate
// off serves the honest id-only placeholder instead of the conversation
// title. `suggestedEntities()` feeds the Shortcuts argument picker, the
// new `RepoStatusIntent` answers a per-repository "what is it doing?"
// question from the M200 fixture rules (metadata-only counts, INV-15's
// attention semantics), and the parameterized Siri phrase ("Status of
// … in ContextBraid") lands the interpolation plumbing M99 deferred.
//
// ADR 0020 §5 (the app is a pure protocol client) holds here too: the
// intents open their own short-lived daemon session per perform — a
// Shortcuts invocation is user-initiated, so the connect cost is the
// honest price — and execute through the shared
// `BraidSessionClient.perform` seam the URL router uses, so a
// `braid://focus/...` link and the Focus Repo intent are the same
// action to the daemon. Entities for repositories and agent sessions
// feed the Shortcuts argument picker, and `IndexedEntity` puts them in
// Spotlight (the M99 T2 donation mechanism — the system donates intent
// runs automatically; the queries supply the indexed entities).
//
// Every user-visible string rides `Localizable.xcstrings` (all 14
// supported locales, A1: "intents are localized") — the labels below
// are the catalog's keys, never a hard-coded language (INV-07).

import AppIntents
import BraidClient
import BraidUI
import Foundation

// MARK: - Daemon access

/// One short-lived daemon session per intent perform (the views'
/// long-lived sessions are a UI luxury Shortcuts runs do not need).
private enum BraidIntentDaemon {
    /// Runs `body` against a fresh client session, closing it on the
    /// way out either way.
    static func withSession<T>(
        clientVersion: String = MenuBarViewModel.defaultClientVersion,
        _ body: (BraidClient) async throws -> T
    ) async throws -> T {
        let client = BraidClient(transport: PosixSocketTransport())
        do {
            _ = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            let value = try await body(client)
            await client.close()
            return value
        } catch {
            await client.close()
            throw error
        }
    }
}

// MARK: - Entities (T2: Repo/Session with Spotlight donation)

/// One repository the Shortcuts picker and Spotlight offer. The stable
/// id is the daemon's repository name (the exact name `repo.mute`,
/// `repo.open` and the focus route address).
struct BraidRepoEntity: AppEntity, IndexedEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Repository")
    static let defaultQuery = BraidRepoEntityQuery()

    var id: String
    var name: String
    var path: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)", subtitle: "\(path)")
    }
}

/// The repository query: the fresh `repo.list` catalogue (M66 T3) —
/// never a cached guess of the daemon's discovery state. M200 T2: the
/// Shortcuts picker's upfront suggestions ride the same live catalogue.
struct BraidRepoEntityQuery: EntityQuery, EntityStringQuery, EnumerableEntityQuery {
    func entities(for identifiers: [String]) async throws -> [BraidRepoEntity] {
        try await Self.snapshot().filter { identifiers.contains($0.id) }
    }

    func entities(matching string: String) async throws -> [BraidRepoEntity] {
        try await Self.snapshot().filter { $0.name.localizedCaseInsensitiveContains(string) }
    }

    func allEntities() async throws -> [BraidRepoEntity] {
        try await Self.snapshot()
    }

    /// M200 T2: the picker's upfront suggestions (the same fresh
    /// catalogue — repository names and paths are the metadata M100
    /// donates regardless of the title gate).
    func suggestedEntities() async throws -> [BraidRepoEntity] {
        try await Self.snapshot()
    }

    private static func snapshot() async throws -> [BraidRepoEntity] {
        try await BraidIntentDaemon.withSession { client in
            let repos = try await client.listRepos()
            return repos.map { BraidRepoEntity(id: $0.name, name: $0.name, path: $0.path) }
        }
    }
}

/// One M72 agent session the Shortcuts picker and Spotlight offer. The
/// stable id is the session id the deep link and `session.timeline`
/// address.
struct BraidSessionEntity: AppEntity, IndexedEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Agent Session")
    static let defaultQuery = BraidSessionEntityQuery()

    var id: String
    var title: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(title)")
    }
}

/// The session query over the folded dashboard (metadata only — never
/// conversation content, the M72 rule). M200 T2: the display titles run
/// through the `AssistantPrivacyFilter`, so the daemon-owned
/// `privacy.spotlight_indexing` gate (M100, defaults off) governs what
/// the picker and the Spotlight donation see — gate off serves the
/// honest id-only placeholder instead of the conversation title.
struct BraidSessionEntityQuery: EntityQuery, EntityStringQuery, EnumerableEntityQuery {
    func entities(for identifiers: [String]) async throws -> [BraidSessionEntity] {
        try await Self.snapshot().filter { identifiers.contains($0.id) }
    }

    func entities(matching string: String) async throws -> [BraidSessionEntity] {
        try await Self.snapshot().filter { $0.title.localizedCaseInsensitiveContains(string) }
    }

    func allEntities() async throws -> [BraidSessionEntity] {
        try await Self.snapshot()
    }

    /// M200 T2: the Shortcuts picker's upfront suggestions ride the same
    /// gated snapshot — the picker never sees more than the gate allows.
    func suggestedEntities() async throws -> [BraidSessionEntity] {
        try await Self.snapshot()
    }

    private static func snapshot() async throws -> [BraidSessionEntity] {
        try await BraidIntentDaemon.withSession { client in
            let payload = try await client.getDashboard()
            // The gate is daemon-owned; an older daemon's absent value
            // reads as off (never guess permission, INV-09).
            let config = try? await client.getConfiguration()
            let filter = AssistantPrivacyFilter(spotlightIndexing: config?.spotlight_indexing)
            return (payload.sessions ?? []).map { session in
                BraidSessionEntity(
                    id: session.id,
                    title: filter.entityDisplayTitle(
                        sessionId: session.id,
                        title: session.title ?? session.conversation_id
                    )
                )
            }
        }
    }
}

// MARK: - Intents (T2: the six actions)

/// Focus Repo (T2): hands focus to the repository's live agent tab, or
/// its editor window when no tab is bound — the same resolution the
/// `braid://focus/<repo>` route takes.
struct FocusRepoIntent: AppIntent {
    static let title: LocalizedStringResource = "Focus Repo"
    static let description = IntentDescription(
        "Focuses a repository's agent tab or editor window.",
        categoryName: "ContextBraid"
    )

    @Parameter(title: "Repo")
    var repo: BraidRepoEntity

    func perform() async throws -> some IntentResult {
        try await BraidIntentDaemon.withSession { client in
            let payload = try await client.getDashboard()
            let resolved = BraidURLActionResolver.resolve(
                .focusRepo(name: repo.id),
                payload: payload,
                artifacts: []
            )
            try await client.perform(resolved, socketPath: BraidClient.defaultSocketPath())
        }
        return .result()
    }
}

/// Jump to Next Alert (T2): the same v1 `jump_next_alert` line the
/// Raycast `jump-alert` verb and the M98 hotkey send.
struct JumpToNextAlertIntent: AppIntent {
    static let title: LocalizedStringResource = "Jump to Next Alert"
    static let description = IntentDescription(
        "Jumps to the next agent alert.",
        categoryName: "ContextBraid"
    )

    func perform() async throws -> some IntentResult {
        try await BraidIntentDaemon.withSession { client in
            try await client.jumpToNextAlert(socketPath: BraidClient.defaultSocketPath())
        }
        return .result()
    }
}

/// Mute Repo (T2): arms the 8 h mute window (`repo.mute`, the M0
/// semantics) — the same honest write the menu bar's mute toggle does.
struct MuteRepoIntent: AppIntent {
    static let title: LocalizedStringResource = "Mute Repo"
    static let description = IntentDescription(
        "Mutes notifications for a repository for 8 hours.",
        categoryName: "ContextBraid"
    )

    @Parameter(title: "Repo")
    var repo: BraidRepoEntity

    func perform() async throws -> some IntentResult & ProvidesDialog {
        try await BraidIntentDaemon.withSession { client in
            _ = try await client.muteRepo(name: repo.id, durationMs: 8 * 60 * 60 * 1000)
        }
        return .result(dialog: IntentDialog(verbatim: String(localized: "Notifications muted for 8 hours")))
    }
}

/// Get Agent Status (T2): reads the folded dashboard and answers the
/// honest summary (A1's "read statuses" — the `AgentStatusSummary`
/// derivation is pinned by `AgentStatusSummaryTests`).
struct GetAgentStatusIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Agent Status"
    static let description = IntentDescription(
        "Reads the live agent status summary.",
        categoryName: "ContextBraid",
        supportsBackgroundExecution: true
    )

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let summary = try await BraidIntentDaemon.withSession { client in
            let payload = try await client.getDashboard()
            return AgentStatusSummary.derive(
                payload: payload,
                nowMs: UInt64(Date().timeIntervalSince1970 * 1000)
            )
        }
        let lines = [
            "\(String(localized: "Live agent sessions")): \(summary.liveCount)",
            "\(String(localized: "Tracked repositories")): \(summary.repoCount)",
            "\(String(localized: "Needs attention")): \(summary.attentionCount)",
        ]
        return .result(dialog: IntentDialog(verbatim: lines.joined(separator: "\n")))
    }
}

/// Repo Agent Status (M200 T2: "App Intents entities/queries tuned for
/// Siri/Shortcuts/Spotlight intelligence"): the parameterized
/// per-repository status question — "what is it doing in this repo?" —
/// answered from the same fixture rules the Raycast AI tools use
/// (`AssistantAnswers.repoAnswer`, M99's attention semantics). The dialog
/// is metadata-only by construction (counts, branch, mute state — never
/// tab titles or URLs, INV-11).
struct RepoStatusIntent: AppIntent {
    static let title: LocalizedStringResource = "Repo Agent Status"
    static let description = IntentDescription(
        "Answers what the agents are doing in one repository.",
        categoryName: "ContextBraid",
        supportsBackgroundExecution: true
    )

    @Parameter(title: "Repo")
    var repo: BraidRepoEntity

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let answer = try await BraidIntentDaemon.withSession { client -> RepoStatusAnswer? in
            let payload = try await client.getDashboard()
            return AssistantAnswers.repoAnswer(
                name: repo.id,
                payload: payload,
                nowMs: UInt64(Date().timeIntervalSince1970 * 1000)
            )
        }
        guard let answer else {
            return .result(
                dialog: IntentDialog(
                    verbatim: String(localized: "Untracked repository")
                )
            )
        }
        var lines = [
            "\(String(localized: "Branch")): \(answer.branch)",
            "\(String(localized: "Live agent sessions")): \(answer.liveSessions)",
            "\(String(localized: "Working agents")): \(answer.workingAgents)",
            "\(String(localized: "Needs attention")): \(answer.needsAttention ? 1 : 0)",
            "\(String(localized: "Dirty files")): \(answer.dirtyFiles)",
        ]
        if answer.workingAgents == 0 && answer.attentionAgents == 0 {
            lines.append(String(localized: "No live agents"))
        }
        if answer.muted {
            lines.append(String(localized: "Muted for now"))
        }
        return .result(dialog: IntentDialog(verbatim: lines.joined(separator: "\n")))
    }
}

/// Open Artifact (T2): opens the repository an artifact was captured
/// from — the strongest "open" the app surfaces today (the dedicated
/// artifact inbox is M139's row), the same resolution the
/// `braid://artifact/<id>` route takes.
struct OpenArtifactIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Artifact"
    static let description = IntentDescription(
        "Opens the repository an artifact was captured from.",
        categoryName: "ContextBraid"
    )

    @Parameter(title: "Artifact")
    var artifact: String?

    func perform() async throws -> some IntentResult & ProvidesDialog {
        guard let artifact, !artifact.isEmpty else {
            return .result(
                dialog: IntentDialog(verbatim: String(localized: "Name an artifact id to open"))
            )
        }
        try await BraidIntentDaemon.withSession { client in
            let artifacts = (try? await client.listArtifacts(limit: 200)) ?? []
            let resolved = BraidURLActionResolver.resolve(
                .artifact(id: artifact),
                payload: DashboardPayload(projects: [], sessions: nil),
                artifacts: artifacts
            )
            try await client.perform(resolved, socketPath: BraidClient.defaultSocketPath())
        }
        return .result(dialog: IntentDialog(verbatim: String(localized: "Artifact repository opened")))
    }
}

/// Pause (T2): toggles the M91 pause gate through the exact seam the
/// menu bar uses — write the v1 shim line, then re-read the daemon's
/// config so the answer is the honest state (INV-15, never a local
/// flip).
struct PauseContextBraidIntent: AppIntent {
    static let title: LocalizedStringResource = "Pause ContextBraid"
    static let description = IntentDescription(
        "Toggles the ContextBraid notification pause gate.",
        categoryName: "ContextBraid"
    )

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let nowPaused = try await BraidIntentDaemon.withSession { client in
            let config = try await client.getConfiguration()
            let target = !(config.paused ?? false)
            try await client.setNotificationsPaused(target, socketPath: BraidClient.defaultSocketPath())
            let readBack = try await client.getConfiguration()
            return readBack.paused ?? target
        }
        return .result(
            dialog: IntentDialog(
                verbatim: String(localized: nowPaused ? "Notifications are paused" : "Notifications are live")
            )
        )
    }
}

// MARK: - App Shortcuts (T3: the Siri phrases ride AppShortcuts.xcstrings)

/// The Siri phrases Spotlight and Siri offer. The M99 parameterless
/// phrases stay the always-on entry points; M200 T2 adds the first
/// parameterized phrase (the interpolation plumbing M99 deferred to this
/// row): the repo parameter rides the phrase's `${repo}` slot and the
/// phrase localizations live in `AppShortcuts.xcstrings` like the rest.
struct ContextBraidShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: FocusRepoIntent(),
            phrases: ["Focus repo in ContextBraid"],
            shortTitle: "Focus Repo",
            systemImageName: "arrow.up.forward.app"
        )
        AppShortcut(
            intent: JumpToNextAlertIntent(),
            phrases: ["Next agent alert in ContextBraid"],
            shortTitle: "Jump to Next Alert",
            systemImageName: "exclamationmark.arrow.circlepath"
        )
        AppShortcut(
            intent: GetAgentStatusIntent(),
            phrases: ["ContextBraid status"],
            shortTitle: "Get Agent Status",
            systemImageName: "antenna.radiowaves.left.and.right"
        )
        AppShortcut(
            intent: RepoStatusIntent(),
            phrases: [
                "Status of \(\.$repo) in \(.applicationName)",
                "What is \(\.$repo) doing in \(.applicationName)",
            ],
            shortTitle: "Repo Agent Status",
            systemImageName: "antenna.radiowaves.left.and.right"
        )
        AppShortcut(
            intent: PauseContextBraidIntent(),
            phrases: ["Pause ContextBraid"],
            shortTitle: "Pause ContextBraid",
            systemImageName: "pause.circle"
        )
    }
}
