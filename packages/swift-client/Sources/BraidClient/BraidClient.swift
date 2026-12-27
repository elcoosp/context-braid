// `BraidClient.swift` — the protocol v2 session client (M90 T2,
// `docs/milestones/M90.md`: "the UDS client with async/await,
// reconnect/backoff, subscription streams, and a testable transport
// protocol").
//
// The Swift twin of `packages/client/src/socket.ts` (M6 T2): REQ-002 id
// correlation, REQ-011 coded error rejections, REQ-020 one response per
// request, REQ-033 connection-wide event routing. ADR 0020 §2: the app is
// a pure client — it never owns state, it renders the daemon's.

import Foundation

/// The app-facing surface of a daemon session (`BraidClient` real,
/// `BraidClientFake` scripted for previews and tests — M90 T4).
public protocol BraidSessionClient: Sendable {
    /// Handshakes with the daemon (REQ-012/REQ-013) and returns the
    /// negotiated capabilities including the M23 compatibility verdict.
    func openSession(role: ClientRole, component: String, clientVersion: String) async throws -> SessionCapabilities

    /// One `dashboard.get` round trip.
    func getDashboard() async throws -> DashboardPayload

    /// Subscribes (REQ-037) and returns the live update feed: snapshots
    /// and deltas already folded into full dashboard payloads (M8 A2's
    /// "never a corrupted state").
    func subscribeDashboard(includeSnapshot: Bool) async throws -> AsyncStream<DashboardUpdate>

    /// Stops the dashboard subscription (REQ-030, idempotent).
    func unsubscribeDashboard() async

    /// M111 T1 (`docs/milestones/M111.md`): subscribes this connection to
    /// the app channel (`notify.subscribe`, the M9 `Deliver` capability)
    /// and returns the live `notify.deliver` event stream — the alerts the
    /// daemon routes to the subscribed app first. The stream ends when the
    /// client deinitializes (the daemon drops the subscription with the
    /// connection, REQ-036).
    func subscribeNotifications() async throws -> AsyncStream<NotificationDelivery>

    /// One `config.get` round trip — the honest configuration the menu bar
    /// renders (M92 T3, INV-15: the paused flag is the daemon's, never a
    /// local guess).
    func getConfiguration() async throws -> ConfigGetResult

    /// One `config.describe` round trip (M96 T1, `docs/milestones/M96.md`:
    /// "show effective values and their source layer"): the layered view
    /// the settings panes render — every v2 section with its supplying
    /// layer, the exact validation problems and the live values the
    /// editable controls bind to.
    func describeConfiguration() async throws -> ConfigDescribeResult

    /// One `config.set` round trip for the Privacy pane's auto-download
    /// toggle (M96 T2): the answer lists the keys that actually changed.
    func setAutoDownloadZip(_ enabled: Bool) async throws -> [String]

    /// M100 T3 (`docs/milestones/M100.md`): the Spotlight donation gate's
    /// write seam — the settings pane answers the toggle here and the
    /// indexer reads the honest value back through `getConfiguration`.
    func setSpotlightIndexing(_ enabled: Bool) async throws -> [String]

    /// One `config.set` round trip for the General pane's favorite-editor
    /// picker (M96 T1): an unknown registry id is the daemon's coded
    /// `E3003` rejection (REQ-049), surfaced as a typed protocol error.
    func setFavoriteEditor(_ id: String) async throws -> [String]

    /// One `config.set` round trip for the Editors & Terminals pane's
    /// terminal picker (M96 T2 slice 2, the M57 seam): an unknown registry
    /// id is the daemon's coded `E3003` rejection, surfaced as a typed
    /// protocol error.
    func setTerminal(_ id: String) async throws -> [String]

    /// One `config.set` round trip for the Notifications pane's
    /// focused-tab delivery toggle (M96 T2 slice 2): the M110
    /// legacy-equivalent policy derives from the flag, so the preview
    /// re-read makes the pane honest (INV-15).
    func setNotifyWhenFocused(_ enabled: Bool) async throws -> [String]

    /// One `repo.list` round trip (M66 T3): the fresh discovery catalogue
    /// the Repositories pane previews.
    func listRepos() async throws -> [RepoEntry]

    /// One `config.root_options.set` round trip (M96 T2 slice 2,
    /// `docs/milestones/M96.md`: "Repositories: roots, depth, ignore"): the
    /// per-root depth/ignore write seam the Repositories pane edits through.
    /// An unknown root is the daemon's coded `E3003` rejection, a bound
    /// violation the coded `E3004`; callers re-read the describe instead of
    /// trusting the write (INV-15).
    func setRootOptions(
        root: String,
        depth: UInt32?,
        ignore: [String]
    ) async throws -> [String]

    /// One `repo.add` round trip (M119 T1, `docs/milestones/M119.md`: the
    /// onboarding's repo-roots step; the M66 A1 seam — "a new user can add
    /// a root from the UI/CLI and see repos immediately"): validates and
    /// pins the candidate, answering the canonical entry. An invalid path
    /// is the daemon's coded rejection, surfaced as a typed protocol error;
    /// callers re-read the catalogue instead of trusting the write
    /// (INV-15).
    func addRepoRoot(path: String) async throws -> RepoAddResult

    /// One `sound.preview` round trip (M114 T2, `docs/milestones/M114.md`:
    /// "In-app preview in settings"): the daemon resolves the configured
    /// sound for `kind` and delivers the preview banner through the
    /// production notifier — the user hears exactly what the alert will
    /// sound like. M119 T1 lifts the verb into the session surface the
    /// onboarding's notification-test step rides.
    func previewSound(kind: String) async throws -> SoundPreviewResult

    /// One `platforms.catalogue` round trip (M96 T2 slice 2): the M35
    /// platform registry over the protocol — the Agents & Sites, Browsers
    /// and Editors & Terminals panes' catalogue (the installed probe rides
    /// per row).
    func platformCatalogue() async throws -> PlatformCatalogueResult

    /// One `notifications.policies` round trip (M96 T2 slice 2): the M110
    /// policy preview — the effective policy set plus the pause gate — the
    /// Notifications pane renders.
    func notificationPolicies() async throws -> NotificationPoliciesResult

    /// One `permissions.describe` round trip (M97, `docs/milestones/M97.md`):
    /// the permissions center's honest read — the tri-state probe answer
    /// per tracked kind with the why/degrades catalogue, the System
    /// Settings deep link and the T2 stale-grant flag. Every call
    /// re-probes (A1's live re-check), so the on-return refresh is fresh
    /// state, never a cache.
    func describePermissions() async throws -> PermissionsDescribeResult

    /// One `config.export` round trip (M96 slice 3, `docs/milestones/M96.md`
    /// T4: "Import/export settings; reset."): the effective v2 config
    /// document the describe renders — the layered view, portable back
    /// through [`importConfiguration(_:)`].
    func exportConfiguration() async throws -> String

    /// One `config.import` round trip (M96 slice 3): the settings document
    /// write seam — the daemon parses and validates before anything moves,
    /// so a malformed or invalid document is the coded `E3003` rejection
    /// and neither the live config nor the file changes; callers re-read
    /// the describe instead of trusting the write (INV-15).
    func importConfiguration(_ document: String) async throws -> [String]

    /// One `config.reset` round trip (M96 slice 3): restore-defaults for
    /// the named v2 sections (empty = the whole settings document) — the
    /// `[daemon]` transport section is never resettable and an unknown
    /// section is the coded `E3004` rejection.
    func resetConfiguration(sections: [String]) async throws -> [String]

    /// One `repo.mute` round trip (M0 mute semantics): arms (or clears with
    /// `durationMs == 0`) the mute window and returns the effective
    /// muted-until epoch-ms.
    func muteRepo(name: String, durationMs: UInt64) async throws -> UInt64

    /// Flips the "Pause `ContextBraid`" gate (M91 T4) over the v1 shim line
    /// — the documented write seam (`V1Sidecar`; the v2 `config.set` params
    /// stay schema-frozen). Read-back stays honest: callers refresh through
    /// `getConfiguration` instead of guessing the outcome (INV-15).
    func setNotificationsPaused(_ paused: Bool, socketPath: String) async throws

    /// One `inbox.list` round trip (M116 T2, the fast-follow the M117
    /// attention surfaces close): the honest snapshot of the attention
    /// queue — the active items in the shared inbox order plus the badge
    /// counts the surfaces start from (the `inbox.changed` push is the
    /// delta, INV-04).
    func listInbox() async throws -> InboxListResult

    /// One `inbox.ack` round trip (M116 T2; the M118 widget's ack button
    /// performs it — `docs/milestones/M118.md`: "interactive buttons via
    /// App Intents (focus, ack, mute)"): resolves one pending item by
    /// its stable id. The result is the honest answer — `false` for an
    /// unknown or already-resolved id (INV-15), never a fabricated
    /// success.
    func ackInboxItem(id: String) async throws -> InboxAckResult

    /// The `inbox.changed` push stream (M116 T1, gated on
    /// `notify.subscribe`): the queue's badge counts after every raise,
    /// ack, snooze, auto-resolve and snooze-return. A pre-M116 daemon
    /// never advertises the event, so the stream ends empty instead of
    /// guessing (INV-15).
    func subscribeInboxChanges() async throws -> AsyncStream<InboxChangedEvent>

    /// One `notifications.focus` round trip (M117 A1,
    /// `docs/milestones/M117.md`: "Entering a Focus mode applies the
    /// mapped preset within 1 s and reverts on exit") — the seam the
    /// macOS `SetFocusFilterIntent` performs: `active: true` applies the
    /// mapped preset, `false` is the `deactivate` revert. The result is
    /// the honest outcome (an unmapped mode answers `preset: nil`, a
    /// broken map is the coded `E3003`).
    func applyFocusMode(_ mode: String, active: Bool) async throws -> NotificationsFocusResult

    /// One `config.set` round trip for the Notifications pane's Focus map
    /// (M117 T2: "Settings to map Focus modes to policy presets") — the
    /// edited **full** map (mode → preset; a removal is an absent key).
    /// An entry naming an undefined preset is the daemon's coded `E3003`,
    /// surfaced as a typed protocol error.
    func setFocusMap(_ map: [String: String]) async throws -> [String]

    // MARK: Shortcuts pane (M98, `docs/milestones/M98.md`)

    /// One `shortcuts.describe` round trip (M98 T1/T3): the shortcuts
    /// pane's honest read — the six-action catalogue with its locale keys
    /// (A1), help sentences and the T3 Raycast instructions, plus the
    /// effective `[shortcuts]` bindings the layered loader reports and the
    /// section's validation problems.
    func describeShortcuts() async throws -> ShortcutsDescribeResult

    /// One `shortcuts.set` round trip (M98 T2/T3): the per-binding write
    /// seam — upserts one action's binding (canonical form stored) or
    /// removes it (`accelerator: nil`, the per-action off). Unknown
    /// actions, grammar violations and duplicate bindings are the daemon's
    /// coded `E3004` rejection before anything moves (A2); the answer
    /// carries the read-back binding (INV-15).
    func setShortcut(action: String, accelerator: String?) async throws -> String?

    // MARK: Cockpit actions (M93 T2, `docs/milestones/M93.md`)

    /// One `tab.focus` round trip (M0 focus semantics, ⏎ on a session row):
    /// raises the browser tab hosting the agent conversation. The profile is
    /// omitted when the tab carried none, so the daemon's
    /// `default_profile_id` applies (M46 T1).
    func focusTab(
        browser: String, profileId: String?, windowId: Int64, tabId: Int64
    ) async throws

    /// One `repo.open` round trip (⌘O editor / repo-level ⌘T): opens the
    /// validated repository path in the favorite editor or a terminal —
    /// the daemon validates the path before spawning (M66 T3 seam).
    func openRepo(path: String, target: RepoOpenTarget) async throws

    /// One `terminal.focus` round trip (⌘T on a terminal-backed session,
    /// M57 T1/T2): raises the tab/pane hosting the session's tty (or, for
    /// SSH-forwarded sessions, the local `ssh <host>` tab). Exactly one of
    /// `tty`/`pid`/`remoteHost` must be non-nil (REQ-022 parity).
    func focusTerminal(tty: String?, pid: UInt32?, remoteHost: String?) async throws -> TerminalFocusOutcome

    /// One `learning.correct` round trip with the pin action (⌘P, M105 T1
    /// parity over the M70 correction seam): pins the conversation to the
    /// repo and returns whether the correction was applied.
    func pinSession(platform: String, conversationId: String, repo: String) async throws -> Bool

    /// One `artifact.list` round trip (M132): one bounded page of the
    /// artifact catalogue that powers the cockpit's ZIP/artifacts filters
    /// (T1). The documents are hand-decoded (the artifact types never
    /// joined the M6 schema closure — the `muteRepo` precedent).
    func listArtifacts(limit: UInt32) async throws -> [ArtifactSummary]

    // MARK: Session detail (M95, `docs/milestones/M95.md`)

    /// One `session.timeline` round trip (M95 T1): the bounded turn
    /// history of one session — the completed ring plus the in-flight
    /// turn, metadata only (the detail view's timeline section).
    func sessionTimeline(id: String, limit: UInt32?) async throws -> SessionTimelineResult

    /// One `session.archive` round trip (M72 T4): the user-actioned
    /// lifecycle move; `false` when the id was unknown (INV-14 idempotent).
    func archiveSession(id: String) async throws -> Bool

    /// One `worktree.create` round trip (M68 T1): creates the isolated
    /// `<repo>-<branch>` worktree the detail view's worktree action
    /// offers (created from HEAD when the branch is missing).
    func createWorktree(repoPath: String, branch: String, parentDir: String?) async throws -> WorktreeEntry

    /// One `artifact.apply` round trip (M95 T2): the M140/M141 pipeline
    /// over the protocol — the dry run previews the plan and writes
    /// nothing (INV-12); the real apply lands the isolated worktree and
    /// records the durable mapping.
    func applyArtifact(_ params: ArtifactApplyParams) async throws -> ArtifactApplyResult

    /// One `pack.build` round trip (M95 T2): the M145 builder renders the
    /// context pack the detail view's copy action places on the pasteboard.
    func buildPack(repoPath: String, maxTokens: UInt32?) async throws -> PackBuildResult

    /// Closes the session.
    func close() async
}

/// One folded dashboard update: the payload after applying the event's
/// patches (or its full snapshot) plus the wire facts the UI needs
/// (INV-15: honest recovery state rides through).
public struct DashboardUpdate: Sendable, Equatable {
    /// The per-subscription monotonic sequence of the applied event.
    public let seq: UInt64
    /// True when the payload came from a resync (M8 A2 / REQ-032).
    public let recovery: Bool
    /// The folded dashboard state.
    public let payload: DashboardPayload

    public init(seq: UInt64, recovery: Bool, payload: DashboardPayload) {
        self.seq = seq
        self.recovery = recovery
        self.payload = payload
    }
}

/// The reconnect contract Raycast's `LiveDashboard` follows (M102 T1):
/// exponential backoff with a cap, reset on a successful session.
/// Deterministic and injectable so tests drive it without sleeping.
public struct ReconnectPolicy: Sendable, Equatable {
    /// First retry delay in milliseconds.
    public let baseDelayMs: UInt64
    /// Delay ceiling in milliseconds.
    public let maxDelayMs: UInt64
    /// Growth factor per consecutive failure.
    public let multiplier: Double

    public init(baseDelayMs: UInt64 = 500, maxDelayMs: UInt64 = 10_000, multiplier: Double = 2.0) {
        self.baseDelayMs = baseDelayMs
        self.maxDelayMs = maxDelayMs
        self.multiplier = multiplier
    }

    /// The delay after `attempt` consecutive failures (0-based): 500, 1000,
    /// 2000 … capped at `maxDelayMs`.
    public func delayMs(afterAttempt attempt: UInt64) -> UInt64 {
        var delay = Double(baseDelayMs)
        for _ in 0..<attempt {
            delay *= multiplier
            if delay >= Double(maxDelayMs) {
                return maxDelayMs
            }
        }
        return UInt64(min(delay, Double(maxDelayMs)))
    }
}

/// Injected wall-clock pause for the retry loop (tests record instead of
/// sleeping — M24's deterministic-test rule).
public typealias RetrySleep = @Sendable (UInt64) async throws -> Void

/// The `repo.open` target (`braid_proto::v2::RepoOpenTarget`, M66 T3):
/// the validated repository path opens in the favorite editor or a
/// terminal.
public enum RepoOpenTarget: String, Sendable, Equatable {
    /// Open the repository in the configured favorite editor.
    case editor
    /// Open the repository in a terminal.
    case terminal
}

/// One cockpit-filtered artifact row: the fields of the M131 metadata
/// document the cockpit's ZIP/artifacts filters and detail pane render.
/// Hand-decoded from the `artifact.list` result (the artifact types never
/// joined the M6 schema closure — REQ-008 tolerance for unknown fields
/// keeps the decoder honest about only what it reads).
public struct ArtifactSummary: Equatable, Sendable {
    /// The stable artifact id (`art-<sha12>-<slug>`).
    public let id: String
    /// The capture name (file name); the `.zip` suffix drives the ZIP filter.
    public let name: String
    /// The artifact kind (`archive`, `patch`, `context_pack`, …).
    public let kind: String?
    /// The bound repository path (`location.repo`); `nil` = unassigned.
    public let repoPath: String?
    /// The lifecycle state (`received` / `inspected` / `applied` / `discarded`).
    public let state: String?
    /// The M134 safety verdict (`pending` / `clean` / `suspicious` / `blocked`).
    public let verdict: String?
    /// The ingestion stamp (epoch ms).
    public let createdAtMs: UInt64?

    public init(
        id: String, name: String, kind: String? = nil, repoPath: String? = nil,
        state: String? = nil, verdict: String? = nil, createdAtMs: UInt64? = nil
    ) {
        self.id = id
        self.name = name
        self.kind = kind
        self.repoPath = repoPath
        self.state = state
        self.verdict = verdict
        self.createdAtMs = createdAtMs
    }
}

/// The `terminal.focus` outcome (`braid_platform::terminal::FocusReport`,
/// M57 T2): the honest raise report the cockpit surfaces — `sessionTargeted`
/// `false` means the app-level fallback ran, never a silent ok (INV-15).
public struct TerminalFocusOutcome: Equatable, Sendable {
    /// Whether the session itself was raised (false = app-level fallback).
    public let sessionTargeted: Bool?
    /// The registry terminal the flow ran against.
    public let terminalId: String?
    /// The honest-state note for the outcome.
    public let note: String?

    public init(sessionTargeted: Bool?, terminalId: String?, note: String?) {
        self.sessionTargeted = sessionTargeted
        self.terminalId = terminalId
        self.note = note
    }
}

/// The default sleep: cooperative, cancellable.
public func defaultRetrySleep(_ ms: UInt64) async throws {
    try await Task.sleep(nanoseconds: ms * 1_000_000)
}

/// The real protocol v2 client over a [`BraidTransport`].
public actor BraidClient: BraidSessionClient {
    /// The daemon socket default (M0 H-003 run dir); mirrors the daemon
    /// override and `packages/client` `defaultSocketPath`.
    public static func defaultSocketPath(environment: [String: String] = ProcessInfo.processInfo.environment) -> String {
        if let runDir = environment["CONTEXT_BRAID_RUN_DIR"]?.trimmingCharacters(in: .whitespacesAndNewlines), !runDir.isEmpty {
            return runDir + "/braid.sock"
        }
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        return home + "/Library/Application Support/ContextBraid/run/braid.sock"
    }

    private let transport: BraidTransport
    private let requestTimeoutMs: UInt64
    private let sleep: RetrySleep
    /// The fresh-transport factory the v1 toggle sidecar uses (M92 T2):
    /// production builds a real `PosixSocketTransport` per toggle, tests
    /// script the frames (§8: the first line decides, so the sidecar needs
    /// its own connection anyway).
    private let v1TransportFactory: @Sendable () -> BraidTransport

    private var nextRequestId = 0
    private var pending: [String: PendingRequest] = [:]
    private var eventContinuations: [UUID: AsyncStream<Envelope>.Continuation] = [:]
    private var pumpTask: Task<Void, Never>?
    private var connectedPath: String?
    private var activeFeed: DashboardFeed?

    private struct PendingRequest {
        let continuation: CheckedContinuation<Envelope, Error>
        let timeoutTask: Task<Void, Never>
    }

    /// - Parameters:
    ///   - transport: the socket seam (real POSIX in the app, scripted in
    ///     tests).
    ///   - requestTimeoutMs: per-request timeout (REQ-020 parity with the
    ///     TS client's 5 s default).
    ///   - sleep: the retry pause (injected in tests).
    ///   - v1TransportFactory: builds the sidecar transport for the v1
    ///     pause-toggle line (M92 T2; injected in tests).
    public init(
        transport: BraidTransport,
        requestTimeoutMs: UInt64 = 5_000,
        sleep: @escaping RetrySleep = defaultRetrySleep,
        v1TransportFactory: @escaping @Sendable () -> BraidTransport = { PosixSocketTransport() }
    ) {
        self.transport = transport
        self.requestTimeoutMs = requestTimeoutMs
        self.sleep = sleep
        self.v1TransportFactory = v1TransportFactory
    }

    // MARK: Session lifecycle

    /// Connects and handshakes, retrying with the policy until the daemon
    /// answers (ADR 0020 §2: the app reconnects with the same contract the
    /// other clients use). Returns the negotiated capabilities.
    @discardableResult
    public func connect(
        role: ClientRole = .app,
        component: String = "app",
        clientVersion: String,
        socketPath: String = BraidClient.defaultSocketPath(),
        policy: ReconnectPolicy = ReconnectPolicy(),
        maxAttempts: UInt64 = 10
    ) async throws -> SessionCapabilities {
        var attempt: UInt64 = 0
        while true {
            do {
                return try await openSession(
                    role: role, component: component, clientVersion: clientVersion,
                    socketPath: socketPath
                )
            } catch {
                attempt += 1
                if attempt >= maxAttempts {
                    throw error
                }
                try await sleep(policy.delayMs(afterAttempt: attempt - 1))
            }
        }
    }

    /// Connects (when needed), starts the inbound pump, sends
    /// `session.open` (REQ-012/REQ-014) and returns the capabilities.
    /// The [`BraidSessionClient`] witness is the exact three-parameter
    /// signature — protocol witnesses must match a requirement's
    /// parameters exactly (a defaulted extra parameter does not witness),
    /// so this form delegates to the socket-addressable variant below.
    public func openSession(
        role: ClientRole,
        component: String,
        clientVersion: String
    ) async throws -> SessionCapabilities {
        try await openSession(
            role: role,
            component: component,
            clientVersion: clientVersion,
            socketPath: Self.defaultSocketPath()
        )
    }

    /// The socket-addressable `session.open` (the loopback and golden
    /// tests drive a non-default socket): connects, then sends the same
    /// REQ-012/REQ-014 handshake as the witness above.
    @discardableResult
    public func openSession(
        role: ClientRole,
        component: String = "app",
        clientVersion: String,
        socketPath: String = BraidClient.defaultSocketPath()
    ) async throws -> SessionCapabilities {
        if connectedPath != socketPath {
            try await transport.connect(path: socketPath)
            connectedPath = socketPath
            startPump()
        }
        let envelope = try await request(
            "session.open",
            params: JSONValue([
                "role": .string(role.rawValue),
                "client_version": .string(clientVersion),
                "accept": .array([.string("v2")]),
                "component": .string(component),
                "protocol_min": .string("v2"),
                "protocol_max": .string("v2"),
            ])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("session.open answered without a result")
        }
        return try decode(result, as: SessionCapabilities.self, method: "session.open")
    }

    /// Closes the session and the transport.
    public func close() async {
        for (_, pending) in pending {
            pending.timeoutTask.cancel()
            pending.continuation.resume(throwing: BraidClientError.disconnected)
        }
        pending.removeAll()
        for (_, continuation) in eventContinuations {
            continuation.finish()
        }
        eventContinuations.removeAll()
        pumpTask?.cancel()
        pumpTask = nil
        connectedPath = nil
        await transport.close()
    }

    // MARK: Requests

    /// Sends one request and awaits the correlated response (REQ-020),
    /// rejecting coded error envelopes (REQ-011) and timing out per
    /// `requestTimeoutMs`.
    public func request(
        _ method: String,
        params: JSONValue = JSONValue([:]),
        timeoutMs: UInt64? = nil
    ) async throws -> Envelope {
        let id = "c\(nextRequestId)"
        nextRequestId += 1
        // Generated memberwise init: arguments follow the alphabetical
        // field order of the schema projection.
        let envelope = Envelope(
            data: nil,
            error: nil,
            event: nil,
            id: id,
            kind: .request,
            method: method,
            params: params,
            result: nil,
            ts: nil,
            v: 2
        )
        let line = try encodeLine(envelope)
        return try await withCheckedThrowingContinuation { continuation in
            let timeout = UInt64(timeoutMs ?? requestTimeoutMs)
            let resumeId = id
            let timeoutTask = Task { [weak self] in
                try? await Task.sleep(nanoseconds: timeout * 1_000_000)
                await self?.failPending(resumeId, error: .requestTimeout(method: method))
            }
            pending[id] = PendingRequest(continuation: continuation, timeoutTask: timeoutTask)
            Task { [weak self] in
                do {
                    try await self?.transport.send(line)
                } catch {
                    await self?.failPending(resumeId, error: .transport("\(error)"))
                }
            }
        }
    }

    /// Fails the still-pending request (timeout or send failure).
    private func failPending(_ id: String, error: BraidClientError) {
        guard let pendingRequest = pending.removeValue(forKey: id) else { return }
        pendingRequest.timeoutTask.cancel()
        pendingRequest.continuation.resume(throwing: error)
    }

    // MARK: Dashboard surface (M8/M90 T2)

    public func getDashboard() async throws -> DashboardPayload {
        let envelope = try await request("dashboard.get")
        guard let result = envelope.result else {
            throw BraidClientError.transport("dashboard.get answered without a result")
        }
        return try decode(result, as: DashboardPayload.self, method: "dashboard.get")
    }

    public func subscribeDashboard(includeSnapshot: Bool = true) async throws -> AsyncStream<DashboardUpdate> {
        let envelope = try await request(
            "dashboard.subscribe",
            params: JSONValue(["include_snapshot": .bool(includeSnapshot)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("dashboard.subscribe answered without a result")
        }
        let subscribed = try decode(result, as: DashboardSubscribeResult.self, method: "dashboard.subscribe")
        let feed = DashboardFeed(client: self, subscriptionId: subscribed.subscription_id)
        if let snapshot = subscribed.snapshot {
            feed.seedSnapshot(snapshot)
        }
        activeFeed = feed
        return feed.updates()
    }

    /// Stops the active dashboard subscription (REQ-030, idempotent).
    public func unsubscribeDashboard() async {
        guard let feed = activeFeed else { return }
        activeFeed = nil
        await feed.stop()
    }

    /// M111 T1: one `notify.subscribe` round trip (params ride the empty
    /// `NotifySubscribeParams` — the subscription binds to the connection,
    /// REQ-036), then the `notify.deliver` events decoded off the
    /// connection-wide event stream. The event name comes back in the
    /// answer and is matched exactly (REQ-035's stable routing table); a
    /// malformed delivery is skipped, never fatal for the stream (REQ-034
    /// parity).
    public func subscribeNotifications() async throws -> AsyncStream<NotificationDelivery> {
        let envelope = try await request("notify.subscribe")
        guard let result = envelope.result else {
            throw BraidClientError.transport("notify.subscribe answered without a result")
        }
        let subscribed = try decode(
            result, as: NotifySubscribeResult.self, method: "notify.subscribe"
        )
        let (stream, continuation) = AsyncStream.makeStream(
            of: NotificationDelivery.self, bufferingPolicy: .unbounded
        )
        let events = events()
        Task { [weak self] in
            for await envelope in events {
                guard envelope.kind == .event, envelope.event == subscribed.event,
                    let payload = envelope.data ?? envelope.result
                else { continue }
                guard let self else {
                    continuation.finish()
                    return
                }
                if let delivery = try? await self.decode(
                    payload, as: NotificationDelivery.self, method: "notify.deliver"
                ) {
                    continuation.yield(delivery)
                }
            }
            continuation.finish()
        }
        return stream
    }

    /// M115 T1 (`docs/milestones/M115.md`): the withdrawal stream — the
    /// same `notify.subscribe` round trip (idempotent, REQ-036) filtered to
    /// the `notify.withdraw` event the daemon advertises in
    /// `withdraw_event`. A pre-M115 daemon omits the field, so the client
    /// returns an empty-ended stream instead of guessing (INV-15).
    public func subscribeWithdrawals() async throws -> AsyncStream<NotificationWithdrawal> {
        let envelope = try await request("notify.subscribe")
        guard let result = envelope.result else {
            throw BraidClientError.transport("notify.subscribe answered without a result")
        }
        let subscribed = try decode(
            result, as: NotifySubscribeResult.self, method: "notify.subscribe"
        )
        let (stream, continuation) = AsyncStream.makeStream(
            of: NotificationWithdrawal.self, bufferingPolicy: .unbounded
        )
        let events = events()
        Task { [weak self] in
            for await envelope in events {
                guard envelope.kind == .event, envelope.event == "notify.withdraw",
                    let payload = envelope.data ?? envelope.result
                else { continue }
                guard let self else {
                    continuation.finish()
                    return
                }
                if let withdrawal = try? await self.decode(
                    payload, as: NotificationWithdrawal.self, method: "notify.withdraw"
                ) {
                    continuation.yield(withdrawal)
                }
            }
            continuation.finish()
        }
        _ = subscribed
        return stream
    }

    /// One `inbox.list` round trip (M116 T2, closed by the M117 attention
    /// surfaces): the generated-free hand mirror decodes the snapshot the
    /// menu bar and Dock badge start from.
    public func listInbox() async throws -> InboxListResult {
        let envelope = try await request("inbox.list")
        guard let result = envelope.result else {
            throw BraidClientError.transport("inbox.list answered without a result")
        }
        return try decode(result, as: InboxListResult.self, method: "inbox.list")
    }

    /// One `inbox.ack` round trip (M116 T2, the widget ack button's
    /// verb, M118 T1): carries the item's stable id, decodes the honest
    /// `{resolved}` answer.
    public func ackInboxItem(id: String) async throws -> InboxAckResult {
        let envelope = try await request(
            "inbox.ack",
            params: JSONValue(["id": .string(id)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("inbox.ack answered without a result")
        }
        return try decode(result, as: InboxAckResult.self, method: "inbox.ack")
    }

    /// The `inbox.changed` push stream (M116 T1): rides the same
    /// `notify.subscribe` round trip as the delivery/withdrawal streams,
    /// filtered to the event name the subscription advertises
    /// (`inbox_event`). A pre-M116 daemon omits the field — the stream
    /// ends empty (INV-15), never a fabricated count.
    public func subscribeInboxChanges() async throws -> AsyncStream<InboxChangedEvent> {
        let envelope = try await request("notify.subscribe")
        guard let result = envelope.result else {
            throw BraidClientError.transport("notify.subscribe answered without a result")
        }
        let subscribed = try decode(
            result, as: NotifySubscribeResult.self, method: "notify.subscribe"
        )
        let (stream, continuation) = AsyncStream.makeStream(
            of: InboxChangedEvent.self, bufferingPolicy: .unbounded
        )
        guard let inboxEvent = subscribed.inbox_event else {
            continuation.finish()
            return stream
        }
        let events = events()
        Task { [weak self] in
            for await envelope in events {
                guard envelope.kind == .event, envelope.event == inboxEvent,
                    let payload = envelope.data ?? envelope.result
                else { continue }
                guard let self else {
                    continuation.finish()
                    return
                }
                if let changed = try? await self.decode(
                    payload, as: InboxChangedEvent.self, method: "inbox.changed"
                ) {
                    continuation.yield(changed)
                }
            }
            continuation.finish()
        }
        return stream
    }

    /// One `notifications.focus` round trip (M117 A1) — the seam the
    /// macOS `SetFocusFilterIntent` performs on engage and on
    /// `deactivate`. Act scope on the daemon (the delivery switch).
    public func applyFocusMode(_ mode: String, active: Bool) async throws -> NotificationsFocusResult {
        let params: [String: JSONValue] = [
            "mode": .string(mode),
            "active": .bool(active),
        ]
        let envelope = try await request("notifications.focus", params: JSONValue(params))
        guard let result = envelope.result else {
            throw BraidClientError.transport("notifications.focus answered without a result")
        }
        return try decode(
            result, as: NotificationsFocusResult.self, method: "notifications.focus"
        )
    }

    /// One `config.set` round trip for the Focus map (M117 T2): the edited
    /// full map replaces the configured one, so a removal is an absent
    /// key (the M114 sound-map precedent).
    public func setFocusMap(_ map: [String: String]) async throws -> [String] {
        let entries: [String: JSONValue] = map.mapValues { .string($0) }
        let params: [String: JSONValue] = ["focus_map": .object(entries)]
        let envelope = try await request("config.set", params: JSONValue(params))
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.set answered without a result")
        }
        let answer = try decode(result, as: ConfigSetResult.self, method: "config.set")
        return answer.changed
    }

    // MARK: Config + toggles (M92 T2/T3)

    /// One `config.get` round trip: the honest view the menu bar and the
    /// settings surface render, including the M92 additive `paused` flag.
    public func getConfiguration() async throws -> ConfigGetResult {
        let envelope = try await request("config.get")
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.get answered without a result")
        }
        return try decode(result, as: ConfigGetResult.self, method: "config.get")
    }

    /// One `config.describe` round trip (M96 T1): the generated twin
    /// decodes the layered answer — per-section provenance rides the same
    /// `ConfigSectionProvenance` the schema projects.
    public func describeConfiguration() async throws -> ConfigDescribeResult {
        let envelope = try await request("config.describe")
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.describe answered without a result")
        }
        return try decode(result, as: ConfigDescribeResult.self, method: "config.describe")
    }

    /// One `sound.preview` round trip (M114 T2): the protocol-surface
    /// implementation — the daemon resolves the configured sound for
    /// `kind` and delivers the preview banner; the answer carries the
    /// resolved sound the user just heard.
    public func previewSound(kind: String) async throws -> SoundPreviewResult {
        let envelope = try await request(
            "sound.preview",
            params: JSONValue(["kind": .string(kind)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("sound.preview answered without a result")
        }
        return try decode(result, as: SoundPreviewResult.self, method: "sound.preview")
    }

    /// One `config.set` round trip for the Privacy pane's auto-download
    /// toggle (M96 T2): the generated `ConfigSetResult` twin decodes the
    /// changed-keys answer; callers refresh the describe instead of
    /// trusting the write (INV-15).
    public func setAutoDownloadZip(_ enabled: Bool) async throws -> [String] {
        let envelope = try await request(
            "config.set",
            params: JSONValue(["auto_download_zip": .bool(enabled)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.set answered without a result")
        }
        return try decode(result, as: ConfigSetResult.self, method: "config.set").changed
    }

    /// One `config.set` round trip for the Privacy pane's Spotlight
    /// toggle (M100 T3): the generated `ConfigSetResult` twin decodes the
    /// changed-keys answer; callers refresh the describe instead of
    /// trusting the write (INV-15).
    public func setSpotlightIndexing(_ enabled: Bool) async throws -> [String] {
        let envelope = try await request(
            "config.set",
            params: JSONValue(["spotlight_indexing": .bool(enabled)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.set answered without a result")
        }
        return try decode(result, as: ConfigSetResult.self, method: "config.set").changed
    }

    /// One `config.set` round trip for the General pane's favorite-editor
    /// picker (M96 T1); the daemon answers `E3003` for an unknown id
    /// (REQ-049) and the picker surfaces the rejection honestly.
    public func setFavoriteEditor(_ id: String) async throws -> [String] {
        let envelope = try await request(
            "config.set",
            params: JSONValue(["favorite_editor": .string(id)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.set answered without a result")
        }
        return try decode(result, as: ConfigSetResult.self, method: "config.set").changed
    }

    /// One `config.set` round trip for the Editors & Terminals pane's
    /// terminal picker (M96 T2 slice 2, the M57 seam): the daemon answers
    /// `E3003` for an unknown registry id and the picker surfaces the
    /// rejection honestly.
    public func setTerminal(_ id: String) async throws -> [String] {
        let envelope = try await request(
            "config.set",
            params: JSONValue(["terminal": .string(id)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.set answered without a result")
        }
        return try decode(result, as: ConfigSetResult.self, method: "config.set").changed
    }

    /// One `config.set` round trip for the Notifications pane's
    /// focused-tab delivery toggle (M96 T2 slice 2).
    public func setNotifyWhenFocused(_ enabled: Bool) async throws -> [String] {
        let envelope = try await request(
            "config.set",
            params: JSONValue(["notify_when_focused": .bool(enabled)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.set answered without a result")
        }
        return try decode(result, as: ConfigSetResult.self, method: "config.set").changed
    }

    /// One `repo.list` round trip (M66 T3): the generated `RepoListResult`
    /// twin decodes the fresh discovery catalogue the Repositories pane
    /// previews.
    public func listRepos() async throws -> [RepoEntry] {
        let envelope = try await request("repo.list")
        guard let result = envelope.result else {
            throw BraidClientError.transport("repo.list answered without a result")
        }
        return try decode(result, as: RepoListResult.self, method: "repo.list").repos
    }

    /// One `repo.add` round trip (M119 T1, `docs/milestones/M119.md`: the
    /// onboarding's repo-roots step; the M66 A1 seam): validates and pins
    /// the candidate, decoding the hand mirror of
    /// `braid_proto::v2::RepoAddResult` — the discovered name, the
    /// canonical path and the pin outcome. An invalid path is the daemon's
    /// coded rejection, surfaced as a typed protocol error.
    public func addRepoRoot(path: String) async throws -> RepoAddResult {
        let envelope = try await request(
            "repo.add",
            params: JSONValue(["path": .string(path)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("repo.add answered without a result")
        }
        return try decode(result, as: RepoAddResult.self, method: "repo.add")
    }

    /// One `config.root_options.set` round trip (M96 T2 slice 2): the
    /// generated `ConfigRootOptionsSetResult` twin decodes the changed-keys
    /// answer; `depth: nil` lifts the per-root bound (the M66 default).
    public func setRootOptions(
        root: String,
        depth: UInt32?,
        ignore: [String]
    ) async throws -> [String] {
        var params: [String: JSONValue] = [
            "root": .string(root),
            "ignore": .array(ignore.map { .string($0) }),
        ]
        if let depth {
            params["depth"] = .int(Int64(depth))
        }
        let envelope = try await request("config.root_options.set", params: JSONValue(params))
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.root_options.set answered without a result")
        }
        return try decode(result, as: ConfigRootOptionsSetResult.self, method: "config.root_options.set").changed
    }

    /// One `platforms.catalogue` round trip (M96 T2 slice 2): the generated
    /// `PlatformCatalogueResult` twin decodes the registry catalogues the
    /// settings panes render.
    public func platformCatalogue() async throws -> PlatformCatalogueResult {
        let envelope = try await request("platforms.catalogue")
        guard let result = envelope.result else {
            throw BraidClientError.transport("platforms.catalogue answered without a result")
        }
        return try decode(result, as: PlatformCatalogueResult.self, method: "platforms.catalogue")
    }

    /// One `notifications.policies` round trip (M96 T2 slice 2): the
    /// generated `NotificationPoliciesResult` twin decodes the M110 policy
    /// preview the Notifications pane renders.
    public func notificationPolicies() async throws -> NotificationPoliciesResult {
        let envelope = try await request("notifications.policies")
        guard let result = envelope.result else {
            throw BraidClientError.transport("notifications.policies answered without a result")
        }
        return try decode(
            result, as: NotificationPoliciesResult.self, method: "notifications.policies")
    }

    /// One `permissions.describe` round trip (M97): the permissions
    /// center's honest read — the generated twin decodes the fresh probe
    /// answer, the per-permission catalogue and the stale-grant flags.
    public func describePermissions() async throws -> PermissionsDescribeResult {
        let envelope = try await request("permissions.describe")
        guard let result = envelope.result else {
            throw BraidClientError.transport("permissions.describe answered without a result")
        }
        return try decode(
            result, as: PermissionsDescribeResult.self, method: "permissions.describe")
    }

    /// One `shortcuts.describe` round trip (M98 T1/T3): the generated
    /// `ShortcutsDescribeResult` twin decodes the catalogue + bindings +
    /// problems answer the shortcuts pane renders.
    public func describeShortcuts() async throws -> ShortcutsDescribeResult {
        let envelope = try await request("shortcuts.describe")
        guard let result = envelope.result else {
            throw BraidClientError.transport("shortcuts.describe answered without a result")
        }
        return try decode(
            result, as: ShortcutsDescribeResult.self, method: "shortcuts.describe")
    }

    /// One `shortcuts.set` round trip (M98 T2/T3): the per-binding write
    /// seam; the answer carries the read-back binding (`nil` after a
    /// removal — INV-15).
    public func setShortcut(action: String, accelerator: String?) async throws -> String? {
        var params: [String: JSONValue] = ["action": .string(action)]
        if let accelerator {
            params["accelerator"] = .string(accelerator)
        }
        let envelope = try await request("shortcuts.set", params: JSONValue(params))
        guard let result = envelope.result else {
            throw BraidClientError.transport("shortcuts.set answered without a result")
        }
        return try decode(result, as: ShortcutsSetResult.self, method: "shortcuts.set").binding
    }

    /// One v1 `cycle_project` line over the sidecar seam (M98 T1: the
    /// cycle-project action) — the exact message Raycast's `cycle-project`
    /// command sends, so the app-side hotkey and the Raycast verb hit the
    /// same daemon seam.
    public func cycleProject(socketPath: String) async throws {
        try await sendV1Line(
            JSONValue([
                "type": .string("cycle_project"),
                "repo_name": .null,
            ]), socketPath: socketPath)
    }

    /// One v1 `jump_next_alert` line over the sidecar seam (M98 T1: the
    /// jump-alert action) — the exact message Raycast's `jump-alert`
    /// command sends.
    public func jumpToNextAlert(socketPath: String) async throws {
        try await sendV1Line(
            JSONValue([
                "type": .string("jump_next_alert"),
            ]), socketPath: socketPath)
    }

    /// Encodes one v1 type-tagged payload as a sidecar line (the
    /// `setNotificationsPaused` idiom).
    private func sendV1Line(_ payload: JSONValue, socketPath: String) async throws {
        guard let data = try? JSONEncoder().encode(payload) else {
            throw BraidClientError.transport("v1 line encoding failed")
        }
        let line = String(data: data, encoding: .utf8) ?? "{}"
        let sidecar = V1Sidecar(transport: v1TransportFactory())
        try await sidecar.sendLine(line, socketPath: socketPath)
    }

    /// One `config.export` round trip (M96 slice 3, T4): the generated
    /// `ConfigExportResult` twin decodes the effective document the panes
    /// render and the import accepts back.
    /// M156 (`docs/milestones/M156.md`): the storage view's usage read —
    /// the per-category sizes/ages, the policy echo and the pending
    /// receipts (the pane's refresh source).
    func storageUsage() async throws -> StorageUsageAnswer
    /// M156: the cleanup preview (the A1 consent split, T1).
    func storageCleanupPreview() async throws -> StorageCleanupPlanAnswer
    /// M156: the one-click cleanup (A1's consent flag rides verbatim;
    /// the daemon re-checks fail-closed).
    func storageCleanupApply(consent: Bool) async throws -> StorageCleanupApplyAnswer
    /// M156: the undo window's restore, by receipt token.
    func storageUndo(token: String) async throws -> StorageUndoAnswer
    /// M163 (`docs/milestones/M163.md`): the confirmed delete-all (the
    /// Privacy pane's button; the daemon refuses without the flag).
    func storageWipe(confirm: Bool) async throws -> StorageWipeAnswer
    public func exportConfiguration() async throws -> String {
        let envelope = try await request("config.export")
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.export answered without a result")
        }
        return try decode(result, as: ConfigExportResult.self, method: "config.export").document
    }

    /// One `storage.usage` round trip (M156 T1): the lean twin decodes
    /// the bounded scan the pane renders.
    public func storageUsage() async throws -> StorageUsageAnswer {
        let envelope = try await request("storage.usage")
        guard let result = envelope.result else {
            throw BraidClientError.transport("storage.usage answered without a result")
        }
        let decoded = try decode(result, as: StorageUsageResultShape.self, method: "storage.usage")
        return decoded.toAnswer()
    }

    /// One `storage.cleanup.preview` round trip (M156 T1): the plan the
    /// pane's apply button renders (the A1 split is part of the answer).
    public func storageCleanupPreview() async throws -> StorageCleanupPlanAnswer {
        let envelope = try await request("storage.cleanup.preview")
        guard let result = envelope.result else {
            throw BraidClientError.transport("storage.cleanup.preview answered without a result")
        }
        return try decode(
            result, as: StorageCleanupPlanAnswer.self, method: "storage.cleanup.preview")
    }

    /// One `storage.cleanup.apply` round trip (M156 T1); A1's consent
    /// flag rides verbatim and a refused plan surfaces as the coded
    /// error the caller renders (INV-15).
    public func storageCleanupApply(consent: Bool) async throws -> StorageCleanupApplyAnswer {
        let envelope = try await request(
            "storage.cleanup.apply",
            params: JSONValue(["consent": .bool(consent)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("storage.cleanup.apply answered without a result")
        }
        return try decode(
            result, as: StorageCleanupApplyAnswer.self, method: "storage.cleanup.apply")
    }

    /// One `storage.undo` round trip (M156 T1): the staged pass returns
    /// before its window closes.
    public func storageUndo(token: String) async throws -> StorageUndoAnswer {
        let envelope = try await request(
            "storage.undo",
            params: JSONValue(["token": .string(token)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("storage.undo answered without a result")
        }
        return try decode(result, as: StorageUndoAnswer.self, method: "storage.undo")
    }

    /// One `storage.wipe` round trip (M163 T3): the confirmed delete-all;
    /// the refusal without the flag surfaces as the coded error the pane
    /// renders (INV-12: the irreversible action is confirmed first).
    public func storageWipe(confirm: Bool) async throws -> StorageWipeAnswer {
        let envelope = try await request(
            "storage.wipe",
            params: JSONValue(["confirm": .bool(confirm)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("storage.wipe answered without a result")
        }
        return try decode(result, as: StorageWipeAnswer.self, method: "storage.wipe")
    }

    /// One `config.import` round trip (M96 slice 3, T4): the generated
    /// `ConfigImportResult` twin decodes the changed-keys answer; a
    /// rejected document surfaces as the typed `E3003` protocol error and
    /// the caller re-reads the describe (INV-15).
    public func importConfiguration(_ document: String) async throws -> [String] {
        let envelope = try await request(
            "config.import",
            params: JSONValue(["document": .string(document)])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.import answered without a result")
        }
        return try decode(result, as: ConfigImportResult.self, method: "config.import").changed
    }

    /// One `config.reset` round trip (M96 slice 3, T4): the generated
    /// `ConfigResetResult` twin decodes the changed-keys answer; an
    /// unknown or non-resettable section surfaces as the typed `E3004`
    /// protocol error.
    public func resetConfiguration(sections: [String]) async throws -> [String] {
        let envelope = try await request(
            "config.reset",
            params: JSONValue(["sections": .array(sections.map { .string($0) })])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("config.reset answered without a result")
        }
        return try decode(result, as: ConfigResetResult.self, method: "config.reset").changed
    }

    /// One `repo.mute` round trip (M0 mute semantics): `durationMs == 0`
    /// clears the window. Returns the effective muted-until epoch-ms. The
    /// result is read straight off the any-shape: `RepoMuteResult` never
    /// joined the M6 schema closure, so there is no generated twin.
    public func muteRepo(name: String, durationMs: UInt64) async throws -> UInt64 {
        let envelope = try await request(
            "repo.mute",
            params: JSONValue([
                "repo_name": .string(name),
                "duration_ms": .int(Int64(durationMs)),
            ])
        )
        guard case let .int(until)? = envelope.result?.objectValue?["muted_until_ms"] else {
            throw BraidClientError.transport("repo.mute answered without muted_until_ms")
        }
        guard until >= 0 else {
            throw BraidClientError.transport("repo.mute answered a negative muted_until_ms")
        }
        return UInt64(until)
    }

    /// M113 T2: arms (never clears) the repo's snooze window from one of
    /// the plan's presets (`ten_minutes`, `one_hour`, `tomorrow`) and
    /// reports the effective bound — the notification snooze buttons' call.
    /// (M118 repair: the splice that landed this verb truncated `muteRepo`'s
    /// tail — the guard/return sat orphaned at file scope and the params
    /// were a dictionary where the seam takes `JSONValue`.)
    public func snoozeRepo(name: String, preset: String) async throws -> UInt64 {
        let envelope = try await request(
            "repo.snooze",
            params: JSONValue([
                "repo_name": .string(name),
                "preset": .string(preset),
            ])
        )
        guard case let .int(until)? = envelope.result?.objectValue?["snoozed_until_ms"] else {
            throw BraidClientError.transport("repo.snooze answered without snoozed_until_ms")
        }
        guard until >= 0 else {
            throw BraidClientError.transport("repo.snooze answered a negative snoozed_until_ms")
        }
        return UInt64(until)
    }

    /// Flips the "Pause `ContextBraid`" gate over the v1 shim (M91 T4's
    /// documented write seam): one catalogued `update_config` line on a
    /// fresh sidecar connection. The outcome is verified by the shim's
    /// ack/error reply — read-back happens through `getConfiguration`.
    public func setNotificationsPaused(_ paused: Bool, socketPath: String) async throws {
        // The params are a JSON object so the flag lands exactly as the v1
        // `IpcMessage::UpdateConfig { paused }` decoder expects it.
        let payload = JSONValue([
            "type": .string("update_config"),
            "paused": .bool(paused),
        ])
        guard let data = try? JSONEncoder().encode(payload) else {
            throw BraidClientError.transport("update_config line encoding failed")
        }
        let line = String(data: data, encoding: .utf8) ?? "{}"
        let sidecar = V1Sidecar(transport: v1TransportFactory())
        try await sidecar.sendLine(line, socketPath: socketPath)
    }

    // MARK: Cockpit actions (M93 T2)

    public func focusTab(
        browser: String, profileId: String?, windowId: Int64, tabId: Int64
    ) async throws {
        // The profile is omitted when the tab carried none: the daemon's
        // serde `default_profile_id` applies (M46 T1) instead of a local
        // guess of the id format.
        var params: [String: JSONValue] = [
            "browser": .string(browser),
            "window_id": .int(windowId),
            "tab_id": .int(tabId),
        ]
        if let profileId {
            params["profile_id"] = .string(profileId)
        }
        let envelope = try await request("tab.focus", params: JSONValue(params))
        guard envelope.error == nil else {
            throw BraidClientError.transport("tab.focus answered with an error")
        }
    }

    public func openRepo(path: String, target: RepoOpenTarget) async throws {
        let envelope = try await request(
            "repo.open",
            params: JSONValue([
                "repo_path": .string(path),
                "target": .string(target.rawValue),
            ])
        )
        guard envelope.error == nil else {
            throw BraidClientError.transport("repo.open answered with an error")
        }
    }

    public func focusTerminal(tty: String?, pid: UInt32?, remoteHost: String?) async throws -> TerminalFocusOutcome {
        var params: [String: JSONValue] = [:]
        if let tty {
            params["tty"] = .string(tty)
        }
        if let pid {
            params["pid"] = .int(Int64(pid))
        }
        if let remoteHost {
            params["remote_host"] = .string(remoteHost)
        }
        let envelope = try await request("terminal.focus", params: JSONValue(params))
        guard let result = envelope.result else {
            throw BraidClientError.transport("terminal.focus answered without a result")
        }
        let object = result.objectValue ?? [:]
        let sessionTargeted: Bool?
        if case let .bool(targeted)? = object["session_targeted"] {
            sessionTargeted = targeted
        } else {
            sessionTargeted = nil
        }
        let terminalId: String?
        if case let .string(id)? = object["terminal_id"] {
            terminalId = id
        } else {
            terminalId = nil
        }
        let note: String?
        if case let .string(text)? = object["note"] {
            note = text
        } else {
            note = nil
        }
        return TerminalFocusOutcome(sessionTargeted: sessionTargeted, terminalId: terminalId, note: note)
    }

    public func pinSession(platform: String, conversationId: String, repo: String) async throws -> Bool {
        // The correction action rides the M70 serde tag shape
        // (`{"kind": "pin", "repo": …}`), the M105 pin-parity params.
        let envelope = try await request(
            "learning.correct",
            params: JSONValue([
                "platform": .string(platform),
                "conversation_id": .string(conversationId),
                "action": JSONValue([
                    "kind": .string("pin"),
                    "repo": .string(repo),
                ]),
            ])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("learning.correct answered without a result")
        }
        guard case let .bool(applied)? = result.objectValue?["applied"] else {
            throw BraidClientError.transport("learning.correct answered without applied")
        }
        return applied
    }

    public func listArtifacts(limit: UInt32) async throws -> [ArtifactSummary] {
        let envelope = try await request(
            "artifact.list",
            params: JSONValue(["limit": .int(Int64(limit))])
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("artifact.list answered without a result")
        }
        guard case let .array(documents)? = result.objectValue?["artifacts"] else {
            throw BraidClientError.transport("artifact.list answered without artifacts")
        }
        return documents.compactMap(Self.decodeArtifactSummary)
    }

    /// Decodes one artifact document leniently (REQ-008): the fields the
    /// cockpit renders; unknown shapes keep the row out instead of lying.
    private static func decodeArtifactSummary(_ value: JSONValue) -> ArtifactSummary? {
        guard let object = value.objectValue else { return nil }
        guard case let .string(id)? = object["id"],
              case let .string(name)? = object["name"] else {
            return nil
        }
        func string(_ key: String) -> String? {
            if case let .string(text)? = object[key] { return text }
            return nil
        }
        var repoPath: String?
        if case let .object(location)? = object["location"],
           case let .string(path)? = location["repo"] {
            repoPath = path
        }
        var createdAtMs: UInt64?
        if case let .int(stamp)? = object["created_at_ms"], stamp >= 0 {
            createdAtMs = UInt64(stamp)
        }
        var verdict: String?
        if case let .object(report)? = object["safety_report"],
           case let .string(entered)? = report["verdict"] {
            verdict = entered
        }
        return ArtifactSummary(
            id: id,
            name: name,
            kind: string("kind"),
            repoPath: repoPath,
            state: string("state"),
            verdict: verdict,
            createdAtMs: createdAtMs
        )
    }

    // MARK: Event routing (REQ-033: connection-wide)

    /// The connection-wide event envelopes, routed to every subscriber.
    // MARK: Session detail (M95)

    /// One `session.timeline` round trip (M95 T1): the bounded turn
    /// history — the generated Codable twins decode the answer.
    public func sessionTimeline(id: String, limit: UInt32?) async throws -> SessionTimelineResult {
        var params: [String: JSONValue] = ["id": .string(id)]
        if let limit {
            params["limit"] = .int(Int64(limit))
        }
        let envelope = try await request("session.timeline", params: JSONValue(params))
        guard let result = envelope.result else {
            throw BraidClientError.transport("session.timeline answered without a result")
        }
        return try decode(result, as: SessionTimelineResult.self, method: "session.timeline")
    }

    /// One `session.archive` round trip (M72 T4): the honest `archived`
    /// verdict rides back (`false` when the id was unknown).
    public func archiveSession(id: String) async throws -> Bool {
        let envelope = try await request(
            "session.archive",
            params: JSONValue(["id": .string(id)])
        )
        guard let result = envelope.result,
            case let .bool(archived)? = result.objectValue?["archived"] else {
            throw BraidClientError.transport("session.archive answered without archived")
        }
        return archived
    }

    /// One `worktree.create` round trip (M68 T1): the generated
    /// `WorktreeCreateResult` twin decodes the created entry.
    public func createWorktree(
        repoPath: String, branch: String, parentDir: String?
    ) async throws -> WorktreeEntry {
        var params: [String: JSONValue] = [
            "repo_path": .string(repoPath),
            "branch": .string(branch),
        ]
        if let parentDir {
            params["parent_dir"] = .string(parentDir)
        }
        let envelope = try await request("worktree.create", params: JSONValue(params))
        guard let result = envelope.result else {
            throw BraidClientError.transport("worktree.create answered without a result")
        }
        return try decode(result, as: WorktreeCreateResult.self, method: "worktree.create")
            .worktree
    }

    /// One `artifact.apply` round trip (M95 T2): the params/result ride
    /// the generated twins (the M95 types joined the schema closure).
    public func applyArtifact(_ params: ArtifactApplyParams) async throws -> ArtifactApplyResult {
        let envelope = try await request(
            "artifact.apply",
            params: try Self.encodeParams(params)
        )
        guard let result = envelope.result else {
            throw BraidClientError.transport("artifact.apply answered without a result")
        }
        return try decode(result, as: ArtifactApplyResult.self, method: "artifact.apply")
    }

    /// One `pack.build` round trip (M95 T2): the rendered pack plus the
    /// manifest accounting (the copy action's payload).
    public func buildPack(repoPath: String, maxTokens: UInt32?) async throws -> PackBuildResult {
        var params: [String: JSONValue] = ["repo_path": .string(repoPath)]
        if let maxTokens {
            params["max_tokens"] = .int(Int64(maxTokens))
        }
        let envelope = try await request("pack.build", params: JSONValue(params))
        guard let result = envelope.result else {
            throw BraidClientError.transport("pack.build answered without a result")
        }
        return try decode(result, as: PackBuildResult.self, method: "pack.build")
    }

    public func events() -> AsyncStream<Envelope> {
        let (stream, continuation) = AsyncStream.makeStream(of: Envelope.self, bufferingPolicy: .unbounded)
        eventContinuations[UUID()] = continuation
        return stream
    }

    /// Starts the inbound pump once per connection: decodes lines into
    /// envelopes, routes responses to pending requests and events to
    /// subscribers.
    private func startPump() {
        pumpTask?.cancel()
        let lines = transport.lines()
        pumpTask = Task { [weak self] in
            for await line in lines {
                guard let envelope = Self.decodeEnvelope(from: line) else {
                    continue // REQ-011 parity: ignore stray noise, never crash
                }
                await self?.route(envelope)
            }
            await self?.handleDisconnect()
        }
    }

    /// Routes one inbound envelope: responses/errors resolve their pending
    /// request; events fan out to subscribers.
    private func route(_ envelope: Envelope) {
        switch envelope.kind {
        case .response, .error:
            let id = envelope.id
            guard let pendingRequest = pending.removeValue(forKey: id) else {
                return
            }
            pendingRequest.timeoutTask.cancel()
            if envelope.kind == .error, let error = envelope.error {
                pendingRequest.continuation.resume(throwing: BraidClientError.protocolError(error))
            } else {
                pendingRequest.continuation.resume(returning: envelope)
            }
        case .event, .request:
            for (_, continuation) in eventContinuations {
                continuation.yield(envelope)
            }
        }
    }

    /// The socket closed: reject everything in flight honestly.
    private func handleDisconnect() {
        for (_, pendingRequest) in pending {
            pendingRequest.timeoutTask.cancel()
            pendingRequest.continuation.resume(throwing: BraidClientError.disconnected)
        }
        pending.removeAll()
    }

    // MARK: Wire helpers

    private func encodeLine(_ envelope: Envelope) throws -> Data {
        var encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        var data = try encoder.encode(envelope)
        data.append(UInt8(ascii: "\n"))
        return data
    }

    private static func decodeEnvelope(from line: Data) -> Envelope? {
        try? JSONDecoder().decode(Envelope.self, from: line)
    }

    /// Encodes a Codable params twin as the wire's any-shape `params`
    /// value (the generated structs' JSON keys are the wire's, REQ-005).
    private static func encodeParams<T: Encodable>(_ value: T) throws -> JSONValue {
        let bytes = try JSONEncoder().encode(value)
        do {
            return try JSONDecoder().decode(JSONValue.self, from: bytes)
        } catch {
            throw BraidClientError.transport("params shape rejected — \(error)")
        }
    }

    private func decode<T: Decodable>(
        _ value: JSONValue, as type: T.Type, method: String
    ) throws -> T {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let bytes = try encoder.encode(value)
        do {
            return try JSONDecoder().decode(T.self, from: bytes)
        } catch {
            throw BraidClientError.transport("\(method): unexpected result shape — \(error)")
        }
    }
}
