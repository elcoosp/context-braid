// `BraidClientFake.swift` — the scripted session client (M90 T4: "Add a
// `BraidClientFake` for UI previews and tests").
//
// Deterministic by construction (M24's fake rule): no clock, no socket —
// the preview consumes the exact `DashboardUpdate` values the view model
// will see from a real `BraidClient`, so a preview that renders is a
// rendering contract, not a mockup.

import Foundation

/// A scripted [`BraidSessionClient`]: previews and tests feed it the
/// capabilities and updates the UI must render; it never touches a socket.
public final class BraidClientFake: BraidSessionClient, @unchecked Sendable {
    // M156: the staged storage answers (the view-model tests' fixtures;
    // tests overwrite these `var`s to stage scenarios).
    var _stagedStorageUsage: StorageUsageAnswer = StorageUsageAnswer(
        categories: [StorageCategoryUsage(category: "artifacts", bytes: 1024, items: 1,
                                          oldestAgeMs: 0, newestAgeMs: 0)],
        artifacts: [], orphanBlobCount: 0, artifactsKeepDays: 30,
        artifactsMaxTotalMb: 0, artifactsAppliedOnly: true,
        undoWindowMs: 3_600_000, pending: [])
    var _stagedCleanupApply: StorageCleanupApplyAnswer = StorageCleanupApplyAnswer(
        token: "cu-1-1", deadlineMs: 3_600_000, stagedBlobs: 0,
        discardedArtifacts: 0, reclaimedBytes: 0)
    var _stagedWipe: StorageWipeAnswer = StorageWipeAnswer(
        categories: [
            StorageWipedCategory(category: "artifact blobs (CAS)", items: 1, bytes: 2_048),
        ],
        reclaimedBytes: 2_048
    )
    var _stagedUndo: StorageUndoAnswer = StorageUndoAnswer(
        restoredBlobs: 0, restoredArtifacts: 0)
    private let lock = NSLock()
    private var capabilities: SessionCapabilities?
    private var dashboard: DashboardPayload
    private var configuration: ConfigGetResult
    /// The staged layered view (M96 T1); unseeded describes throw honestly
    /// instead of inventing a snapshot.
    private var describe: ConfigDescribeResult?
    /// The staged discovery catalogue (M96 T2).
    private var repos: [RepoEntry] = []
    /// The staged `repo.add` answer (M119 T1); unseeded adds throw
    /// honestly instead of inventing a pin.
    private var repoAdd: RepoAddResult?
    /// The staged `sound.preview` answer (M119 T1); unseeded previews
    /// throw honestly instead of inventing a sound.
    private var soundPreview: SoundPreviewResult?
    /// The staged platform catalogue (M96 T2 slice 2); the default mirrors
    /// a fresh answer so previews render without a socket.
    private var catalogue = PlatformCatalogueResult(
        agents: [], browsers: [], terminals: []
    )
    /// The staged policy preview (M96 T2 slice 2); the default mirrors a
    /// fresh daemon (unpaused, the legacy-equivalent global policy absent —
    /// an unseeded preview answers the honest empty set).
    private var policies = NotificationPoliciesResult(active_focus: nil, paused: false, policies: [])
    /// The staged probe answer (M97); unseeded describes throw honestly
    /// instead of inventing a probe run.
    private var permissions: PermissionsDescribeResult?
    /// The staged describe answer (M98); unseeded describes throw honestly
    /// instead of inventing a catalogue.
    private var shortcuts: ShortcutsDescribeResult?
    /// The staged read-back answers `setShortcut` returns, keyed by the
    /// action id; an unseeded action answers `nil` (the removed state).
    private var shortcutBindings: [String: String?] = [:]
    /// The staged export document (M96 slice 3); unseeded exports throw
    /// honestly instead of inventing a document.
    private var exportDocument: String?
    /// The staged changed-keys answer the import write returns (M96
    /// slice 3); the default mirrors a fresh import (nothing changed live).
    private var importChanged: [String] = []
    /// The staged changed-keys answer the reset write returns (M96
    /// slice 3); the default mirrors an already-default reset (nothing
    /// changed live).
    private var resetChanged: [String] = []
    private var muteWindows: [String: UInt64] = [:]
    /// The staged `repo.mute` failure (M124 T2's rollback tests); `nil`
    /// records the write normally, a staged error throws it instead —
    /// the same honest-failure seam the unseeded describes use.
    private var muteError: BraidClientError?
    private var updateContinuations: [UUID: AsyncStream<DashboardUpdate>.Continuation] = [:]
    /// The M111 app-channel subscribers (the fake's stand-in for the
    /// daemon's `notify.subscribe` connection binding, REQ-036).
    private var notificationContinuations: [UUID: AsyncStream<NotificationDelivery>.Continuation] = [:]
    /// The M117 attention-inbox subscribers (the `inbox.changed` push list
    /// the menu bar badge rides).
    private var inboxContinuations: [UUID: AsyncStream<InboxChangedEvent>.Continuation] = [:]
    /// The staged attention snapshot (M116 T2); unseeded lists throw
    /// honestly instead of inventing a queue.
    private var inbox: InboxListResult?
    /// The staged `notifications.focus` answer (M117 A1); unseeded applies
    /// throw honestly instead of inventing a switch outcome.
    private var focusResult: NotificationsFocusResult?
    /// The staged changed-keys answer the Focus-map write returns (M117
    /// T2); the default mirrors a no-change write.
    private var focusMapChanged: [String] = []
    private var history: [String] = []

    /// Starts unconnected: previews call [`seed`] to stage what the UI
    /// should render. The default configuration mirrors a fresh daemon
    /// (`paused` false — M92 T3's honest baseline).
    public init(
        dashboard: DashboardPayload = DashboardPayload(projects: [], sessions: nil),
        configuration: ConfigGetResult = ConfigGetResult(
            auto_download_zip: false,
            editors: [],
            favorite_editor: "",
            min_working_ms: 0,
            notify_when_focused: false,
            paused: false,
            sound_default: nil,
            sound_per_kind: nil,
            sound_rate_limit_ms: nil,
            spotlight_indexing: nil
        )
    ) {
        self.dashboard = dashboard
        self.configuration = configuration
    }

    /// The requests the fake observed, in order (tests assert on the
    /// surface the view model exercises).
    public var requests: [String] {
        lock.lock()
        defer { lock.unlock() }
        return history
    }

    /// Stages the handshake answer.
    public func seed(capabilities: SessionCapabilities) {
        lock.lock()
        self.capabilities = capabilities
        lock.unlock()
    }

    /// Stages the configuration `getConfiguration` returns (M92 T3).
    public func seed(configuration: ConfigGetResult) {
        lock.lock()
        self.configuration = configuration
        lock.unlock()
    }

    /// Stages the layered view `describeConfiguration` answers (M96 T1).
    public func seed(describe: ConfigDescribeResult) {
        lock.lock()
        self.describe = describe
        lock.unlock()
    }

    /// Stages the discovery catalogue `listRepos` answers (M96 T2).
    public func seed(repos: [RepoEntry]) {
        lock.lock()
        self.repos = repos
        lock.unlock()
    }

    /// Stages the `repo.add` answer `addRepoRoot` returns (M119 T1); an
    /// unseeded add throws honestly (INV-15).
    public func seed(repoAdd: RepoAddResult) {
        lock.lock()
        self.repoAdd = repoAdd
        lock.unlock()
    }

    /// Stages the `sound.preview` answer `previewSound` returns (M119
    /// T1); an unseeded preview throws honestly (INV-15).
    public func seed(soundPreview: SoundPreviewResult) {
        lock.lock()
        self.soundPreview = soundPreview
        lock.unlock()
    }

    /// Stages the platform catalogue `platformCatalogue` answers (M96 T2
    /// slice 2).
    public func seed(catalogue: PlatformCatalogueResult) {
        lock.lock()
        self.catalogue = catalogue
        lock.unlock()
    }

    /// Stages the policy preview `notificationPolicies` answers (M96 T2
    /// slice 2).
    public func seed(policies: NotificationPoliciesResult) {
        lock.lock()
        self.policies = policies
        lock.unlock()
    }

    /// Stages the attention snapshot `listInbox` answers (M116 T2); the
    /// M117 attention surfaces start from it.
    public func seed(inbox: InboxListResult) {
        lock.lock()
        self.inbox = inbox
        lock.unlock()
    }

    /// Pushes the badge counts to every open `inbox.changed` stream (the
    /// fake's stand-in for the daemon's push after a queue transition).
    public func push(inboxChange: InboxChangedEvent) {
        lock.lock()
        let continuations = Array(self.inboxContinuations.values)
        lock.unlock()
        for continuation in continuations {
            continuation.yield(inboxChange)
        }
    }

    /// Stages the `notifications.focus` answer `applyFocusMode` returns
    /// (M117 A1).
    public func seed(focusResult: NotificationsFocusResult) {
        lock.lock()
        self.focusResult = focusResult
        lock.unlock()
    }

    /// Stages the changed-keys answer `setFocusMap` returns (M117 T2).
    public func seed(focusMapChanged: [String]) {
        lock.lock()
        self.focusMapChanged = focusMapChanged
        lock.unlock()
    }

    /// Stages the probe answer `describePermissions` returns (M97);
    /// unseeded describes throw honestly instead of inventing a probe run.
    public func seed(permissions: PermissionsDescribeResult) {
        lock.lock()
        self.permissions = permissions
        lock.unlock()
    }

    /// Stages the describe answer `describeShortcuts` returns (M98);
    /// unseeded describes throw honestly instead of inventing a catalogue.
    public func seed(shortcuts: ShortcutsDescribeResult) {
        lock.lock()
        self.shortcuts = shortcuts
        lock.unlock()
    }

    /// Stages the read-back answer `setShortcut(action:)` returns (M98).
    public func seed(shortcutBinding: String?, for action: String) {
        lock.lock()
        self.shortcutBindings[action] = shortcutBinding
        lock.unlock()
    }

    /// Stages the export document `exportConfiguration` answers (M96
    /// slice 3).
    public func seed(exportDocument: String) {
        lock.lock()
        self.exportDocument = exportDocument
        lock.unlock()
    }

    /// Stages the changed-keys answer `importConfiguration` returns (M96
    /// slice 3).
    public func seed(importChanged: [String]) {
        lock.lock()
        self.importChanged = importChanged
        lock.unlock()
    }

    /// Stages the changed-keys answer `resetConfiguration` returns (M96
    /// slice 3).
    public func seed(resetChanged: [String]) {
        lock.lock()
        self.resetChanged = resetChanged
        lock.unlock()
    }

    /// Stages the dashboard snapshot `getDashboard` returns and pushes it
    /// to any open subscription stream as a fresh (non-recovery) update.
    public func seed(dashboard: DashboardPayload) {
        lock.lock()
        self.dashboard = dashboard
        let continuations = Array(updateContinuations.values)
        let seq = nextSeq()
        lock.unlock()
        let update = DashboardUpdate(seq: seq, recovery: false, payload: dashboard)
        for continuation in continuations {
            continuation.yield(update)
        }
    }

    /// Pushes one keyed patch the way a `dashboard.updated` upsert would.
    public func pushPatch(_ patch: DashboardPatch) {
        lock.lock()
        dashboard = DashboardPayload(
            projects: applyDashboardPatches(dashboard.projects, [patch]),
            sessions: nil
        )
        let continuations = Array(updateContinuations.values)
        let seq = nextSeq()
        lock.unlock()
        let update = DashboardUpdate(seq: seq, recovery: false, payload: dashboard)
        for continuation in continuations {
            continuation.yield(update)
        }
    }

    public func openSession(
        role: ClientRole, component: String, clientVersion: String
    ) async throws -> SessionCapabilities {
        lock.lock()
        history.append("session.open")
        let staged = capabilities
        lock.unlock()
        guard let staged else {
            throw BraidClientError.disconnected
        }
        return staged
    }

    public func getDashboard() async throws -> DashboardPayload {
        lock.lock()
        history.append("dashboard.get")
        var staged = dashboard
        let windows = muteWindows
        lock.unlock()
        staged.projects = staged.projects.map { project in
            var project = project
            if let until = windows[project.repo_name] {
                project.muted_until_ms = until == 0 ? nil : until
            }
            return project
        }
        return staged
    }

    public func subscribeDashboard(includeSnapshot: Bool) async throws -> AsyncStream<DashboardUpdate> {
        lock.lock()
        history.append("dashboard.subscribe")
        let (stream, continuation) = AsyncStream.makeStream(
            of: DashboardUpdate.self, bufferingPolicy: .unbounded
        )
        updateContinuations[UUID()] = continuation
        let staged = dashboard
        let seq = nextSeq()
        lock.unlock()
        if includeSnapshot {
            continuation.yield(DashboardUpdate(seq: seq, recovery: false, payload: staged))
        }
        return stream
    }

    public func unsubscribeDashboard() async {
        lock.lock()
        history.append("dashboard.unsubscribe")
        let continuations = Array(updateContinuations.values)
        updateContinuations.removeAll()
        lock.unlock()
        for continuation in continuations {
            continuation.finish()
        }
    }

    /// M111 T1: records the subscribe and hands back the delivery stream
    /// the fake's `deliverNotification` helper feeds.
    public func subscribeNotifications() async throws -> AsyncStream<NotificationDelivery> {
        lock.lock()
        history.append("notify.subscribe")
        let (stream, continuation) = AsyncStream.makeStream(
            of: NotificationDelivery.self, bufferingPolicy: .unbounded
        )
        notificationContinuations[UUID()] = continuation
        lock.unlock()
        return stream
    }

    /// Pushes one delivery into every active app-channel stream (the fake's
    /// stand-in for the daemon's routing notifier broadcast).
    public func deliverNotification(_ delivery: NotificationDelivery) {
        lock.lock()
        let continuations = Array(notificationContinuations.values)
        lock.unlock()
        for continuation in continuations {
            continuation.yield(delivery)
        }
    }

    // MARK: Config + toggles (M92 T2/T3)

    public func getConfiguration() async throws -> ConfigGetResult {
        lock.lock()
        history.append("config.get")
        let staged = configuration
        lock.unlock()
        return staged
    }

    /// Answers the staged layered view; a write through
    /// `setAutoDownloadZip` flips the staged live value so the next
    /// describe reads back honestly (INV-15).
    public func describeConfiguration() async throws -> ConfigDescribeResult {
        lock.lock()
        history.append("config.describe")
        let answer = describe
        lock.unlock()
        guard let answer else {
            throw BraidClientError.transport("no config.describe staged in the fake")
        }
        return answer
    }

    /// Records the write and flips the staged live value (the fake's
    /// stand-in for the daemon's `config.set` + watcher convergence), then
    /// answers the daemon's changed-keys shape.
    public func setAutoDownloadZip(_ enabled: Bool) async throws -> [String] {
        lock.lock()
        history.append("config.set")
        describe?.live.auto_download_zip = enabled
        lock.unlock()
        return ["auto_download_zip"]
    }

    /// Records the write and flips the staged Spotlight gate (M100 T3) —
    /// the same honest read-back contract as `setAutoDownloadZip`.
    public func setSpotlightIndexing(_ enabled: Bool) async throws -> [String] {
        lock.lock()
        history.append("config.set")
        describe?.live.spotlight_indexing = enabled
        lock.unlock()
        return ["spotlight_indexing"]
    }

    /// Records the write and flips the staged favorite editor; the unknown
    /// id rejection is the caller's concern (the fake stages valid ids).
    public func setFavoriteEditor(_ id: String) async throws -> [String] {
        lock.lock()
        history.append("config.set")
        describe?.live.favorite_editor = id
        lock.unlock()
        return ["favorite_editor"]
    }

    /// Records the write and flips the staged terminal default in the
    /// describe's `terminals` section value (M96 T2 slice 2, the honest
    /// read-back the view model re-derives from); the unknown id rejection
    /// is the caller's concern.
    public func setTerminal(_ id: String) async throws -> [String] {
        lock.lock()
        history.append("config.set")
        if let index = describe?.sections.firstIndex(where: { $0.section == "terminals" }) {
            var section = describe!.sections[index]
            var map = section.value.objectValue ?? [:]
            map["default"] = .string(id)
            section.value = .object(map)
            describe?.sections[index] = section
        }
        lock.unlock()
        return ["terminal"]
    }

    /// Records the write and flips the staged focused-tab delivery flag
    /// (M96 T2 slice 2) — the read-back `getConfiguration` answers it.
    public func setNotifyWhenFocused(_ enabled: Bool) async throws -> [String] {
        lock.lock()
        history.append("config.set")
        configuration = ConfigGetResult(
            auto_download_zip: configuration.auto_download_zip,
            editors: configuration.editors,
            favorite_editor: configuration.favorite_editor,
            min_working_ms: configuration.min_working_ms,
            notify_when_focused: enabled,
            paused: configuration.paused,
            sound_default: configuration.sound_default,
            sound_per_kind: configuration.sound_per_kind,
            sound_rate_limit_ms: configuration.sound_rate_limit_ms,
            spotlight_indexing: configuration.spotlight_indexing
        )
        lock.unlock()
        return ["notify_when_focused"]
    }

    /// Answers the staged discovery catalogue.
    public func listRepos() async throws -> [RepoEntry] {
        lock.lock()
        history.append("repo.list")
        let staged = repos
        lock.unlock()
        return staged
    }

    /// Records the write and answers the staged `repo.add` result (M119
    /// T1: the onboarding's repo-roots step). Unseeded adds throw honestly
    /// instead of inventing a pin — INV-15: the fake stages what the UI
    /// must render, it never fabricates a daemon outcome.
    public func addRepoRoot(path: String) async throws -> RepoAddResult {
        lock.lock()
        history.append("repo.add")
        let staged = repoAdd
        lock.unlock()
        guard let staged else {
            throw BraidClientError.transport("no repo.add staged in the fake")
        }
        return staged
    }

    /// Records the round trip and answers the staged `sound.preview`
    /// result (M119 T1: the notification-test step). Unseeded previews
    /// throw honestly instead of inventing a sound.
    public func previewSound(kind: String) async throws -> SoundPreviewResult {
        lock.lock()
        history.append("sound.preview")
        let staged = soundPreview
        lock.unlock()
        guard let staged else {
            throw BraidClientError.transport("no sound.preview staged in the fake")
        }
        return staged
    }

    /// Records the write and upserts the staged root option into the
    /// describe's `repos` section value (the honest read-back the view
    /// model re-derives from); an unknown root is the caller's concern.
    public func setRootOptions(
        root: String,
        depth: UInt32?,
        ignore: [String]
    ) async throws -> [String] {
        lock.lock()
        history.append("config.root_options.set")
        if let index = describe?.sections.firstIndex(where: { $0.section == "repos" }) {
            var section = describe!.sections[index]
            var map = section.value.objectValue ?? [:]
            var options: [JSONValue] = []
            if case let .array(entries)? = map["root_options"] {
                options = entries.filter { $0.objectValue?["path"] != .string(root) }
            }
            var entry: [String: JSONValue] = [
                "path": .string(root),
                "ignore": .array(ignore.map { .string($0) }),
            ]
            if let depth {
                entry["depth"] = .int(Int64(depth))
            }
            options.append(.object(entry))
            map["root_options"] = .array(options)
            section.value = .object(map)
            describe?.sections[index] = section
        }
        lock.unlock()
        var changed = ["repos.root_options[\(root)].ignore"]
        if depth != nil {
            changed.insert("repos.root_options[\(root)].depth", at: 0)
        }
        return changed
    }

    /// Answers the staged platform catalogue.
    public func platformCatalogue() async throws -> PlatformCatalogueResult {
        lock.lock()
        history.append("platforms.catalogue")
        let staged = catalogue
        lock.unlock()
        return staged
    }

    /// Answers the staged policy preview.
    public func notificationPolicies() async throws -> NotificationPoliciesResult {
        lock.lock()
        history.append("notifications.policies")
        let staged = policies
        lock.unlock()
        return staged
    }

    /// Answers the staged attention snapshot; unseeded lists throw
    /// honestly (the fake never invents a queue — INV-15).
    public func listInbox() async throws -> InboxListResult {
        lock.lock()
        history.append("inbox.list")
        let staged = inbox
        lock.unlock()
        guard let staged else {
            throw BraidClientError.transport("no inbox.list staged in the fake")
        }
        return staged
    }

    /// Mirrors the daemon's ack semantics (M116 T2, the M118 widget ack
    /// button's verb): a pending (`new`/`seen`) item leaves the staged
    /// list, the counts follow, the `inbox.changed` push fires with the
    /// updated counts; an unknown id resolves `false` and changes
    /// nothing (INV-15). Unseeded lists throw honestly.
    public func ackInboxItem(id: String) async throws -> InboxAckResult {
        lock.lock()
        history.append("inbox.ack")
        guard var staged = inbox else {
            lock.unlock()
            throw BraidClientError.transport("no inbox.list staged in the fake")
        }
        guard let index = staged.items.firstIndex(where: {
            $0.id == id && ($0.state == "new" || $0.state == "seen")
        }) else {
            lock.unlock()
            return InboxAckResult(resolved: false)
        }
        let state = staged.items[index].state
        staged.items.remove(at: index)
        if state == "new" && staged.counts.new > 0 {
            staged.counts.new -= 1
        } else if state == "seen" && staged.counts.seen > 0 {
            staged.counts.seen -= 1
        }
        inbox = staged
        let counts = staged.counts
        let continuations = Array(self.inboxContinuations.values)
        lock.unlock()
        for continuation in continuations {
            continuation.yield(InboxChangedEvent(counts: counts))
        }
        return InboxAckResult(resolved: true)
    }

    /// Opens an `inbox.changed` stream (M116 T1); a staged
    /// `push(inboxChange:)` reaches it like the daemon's push.
    public func subscribeInboxChanges() async throws -> AsyncStream<InboxChangedEvent> {
        lock.lock()
        history.append("notify.subscribe")
        let (stream, continuation) = AsyncStream.makeStream(
            of: InboxChangedEvent.self, bufferingPolicy: .unbounded
        )
        let token = UUID()
        inboxContinuations[token] = continuation
        lock.unlock()
        continuation.onTermination = { [weak self] _ in
            guard let self else { return }
            self.lock.lock()
            self.inboxContinuations.removeValue(forKey: token)
            self.lock.unlock()
        }
        return stream
    }

    /// Records the focus switch and answers the staged honest outcome
    /// (M117 A1); unseeded applies throw instead of inventing a switch.
    public func applyFocusMode(_ mode: String, active: Bool) async throws -> NotificationsFocusResult {
        lock.lock()
        history.append("notifications.focus:\(mode):\(active)")
        let staged = focusResult
        lock.unlock()
        guard let staged else {
            throw BraidClientError.transport("no notifications.focus staged in the fake")
        }
        return staged
    }

    /// Records the Focus-map write and answers the staged changed keys
    /// (M117 T2); the live effect is the caller's staged describe.
    public func setFocusMap(_ map: [String: String]) async throws -> [String] {
        lock.lock()
        history.append("config.set:focus_map")
        let staged = focusMapChanged
        lock.unlock()
        return staged
    }

    /// Answers the staged probe answer; unseeded describes throw honestly
    /// (the fake never invents a probe run — INV-15).
    public func describePermissions() async throws -> PermissionsDescribeResult {
        lock.lock()
        history.append("permissions.describe")
        let staged = permissions
        lock.unlock()
        guard let staged else {
            throw BraidClientError.transport("no permissions.describe staged in the fake")
        }
        return staged
    }

    /// Answers the staged describe answer; unseeded describes throw
    /// honestly (the fake never invents a catalogue — INV-15).
    public func describeShortcuts() async throws -> ShortcutsDescribeResult {
        lock.lock()
        history.append("shortcuts.describe")
        let staged = shortcuts
        lock.unlock()
        guard let staged else {
            throw BraidClientError.transport("no shortcuts.describe staged in the fake")
        }
        return staged
    }

    /// Records the write and answers the staged read-back for the action
    /// (the pane re-reads the describe instead of trusting this — INV-15).
    public func setShortcut(action: String, accelerator: String?) async throws -> String? {
        lock.lock()
        history.append("shortcuts.set:\(action)")
        let staged = shortcutBindings[action] ?? nil
        lock.unlock()
        return staged
    }

    /// Records the v1 sidecar line the action sent (the cycle-project /
    /// jump-alert dispatches; the fake answers ok, tests pin the call).
    public func cycleProject(socketPath: String) async throws {
        lock.lock()
        history.append("cycle_project")
        lock.unlock()
    }

    /// Records the v1 sidecar line the action sent (the jump-alert
    /// dispatch; the fake answers ok, tests pin the call).
    public func jumpToNextAlert(socketPath: String) async throws {
        lock.lock()
        history.append("jump_next_alert")
        lock.unlock()
    }

    /// Answers the staged export document; unseeded exports throw honestly
    /// (the fake never invents a document — INV-15).
    public func exportConfiguration() async throws -> String {
        lock.lock()
        history.append("config.export")
        let staged = exportDocument
        lock.unlock()
        guard let staged else {
            throw BraidClientError.transport("no config.export staged in the fake")
        }
        return staged
    }

    /// M156: the staged usage answer (the fake's deterministic rows).
    public func storageUsage() async throws -> StorageUsageAnswer {
        stagedStorageUsage
    }

    /// M156: the staged preview answer.
    public func storageCleanupPreview() async throws -> StorageCleanupPlanAnswer {
        StorageCleanupPlanAnswer(items: [], reclaimableBytes: 0, consentRequiredBytes: 0)
    }

    /// M156: the staged apply answer.
    public func storageCleanupApply(consent: Bool) async throws -> StorageCleanupApplyAnswer {
        stagedCleanupApply
    }

    /// M156: the staged undo answer.
    public func storageUndo(token: String) async throws -> StorageUndoAnswer {
        stagedUndo
    }

    /// M163: the staged wipe receipt (the fake records the call; the
    /// confirm flag rides verbatim like the wire's gate expects).
    public func storageWipe(confirm: Bool) async throws -> StorageWipeAnswer {
        lock.lock()
        history.append("storage.wipe")
        lock.unlock()
        return stagedWipe
    }

    /// Records the write and answers the staged changed keys (M96 slice 3);
    /// the document's live effect is the caller's staged describe.
    public func importConfiguration(_ document: String) async throws -> [String] {
        lock.lock()
        history.append("config.import")
        let staged = importChanged
        lock.unlock()
        return staged
    }

    /// Records the write and answers the staged changed keys (M96 slice 3).
    public func resetConfiguration(sections: [String]) async throws -> [String] {
        lock.lock()
        history.append("config.reset")
        let staged = resetChanged
        lock.unlock()
        return staged
    }

    /// Arms (or clears, `durationMs == 0`) the scripted mute window and
    /// returns it — the fake's stand-in for the daemon's effective
    /// `muted_until_ms`. A staged `muteError` throws instead of recording
    /// (the M124 T2 rollback path).
    public func muteRepo(name: String, durationMs: UInt64) async throws -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        if let error = muteError {
            history.append("repo.mute")
            throw error
        }
        let until: UInt64 = durationMs == 0 ? 0 : UInt64(Date().timeIntervalSince1970 * 1000) + durationMs
        muteWindows[name] = until
        history.append("repo.mute")
        return until
    }

    public func snoozeRepo(name: String, preset: String) async throws -> UInt64 {
        // The wall-clock now (the fake never staged a clock — the honest
        // effective bound is the preset window from now).
        let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
        return nowMs + (preset == "one_hour" ? 3_600_000 : (preset == "tomorrow" ? 86_400_000 : 600_000))
    }

    /// Flips the scripted pause flag (the read-back `getConfiguration`
    /// returns) and records the toggle line, so tests pin the call without
    /// a socket.
    public func setNotificationsPaused(_ paused: Bool, socketPath: String) async throws {
        lock.lock()
        history.append("update_config")
        configuration = ConfigGetResult(
            auto_download_zip: configuration.auto_download_zip,
            editors: configuration.editors,
            favorite_editor: configuration.favorite_editor,
            min_working_ms: configuration.min_working_ms,
            notify_when_focused: configuration.notify_when_focused,
            paused: paused,
            sound_default: configuration.sound_default,
            sound_per_kind: configuration.sound_per_kind,
            sound_rate_limit_ms: configuration.sound_rate_limit_ms,
            spotlight_indexing: configuration.spotlight_indexing
        )
        lock.unlock()
    }

    // MARK: Cockpit actions (M93 T2)

    /// Records the focus call; tests assert the addressable facts on
    /// `focusCalls`.
    public func focusTab(
        browser: String, profileId: String?, windowId: Int64, tabId: Int64
    ) async throws {
        lock.lock()
        history.append("tab.focus")
        scriptedFocusCalls.append(CockpitFocusCall(
            browser: browser, profileId: profileId, windowId: windowId, tabId: tabId
        ))
        lock.unlock()
    }

    /// Records the open call (editor/terminal); tests assert the target.
    public func openRepo(path: String, target: RepoOpenTarget) async throws {
        lock.lock()
        history.append("repo.open")
        scriptedOpenCalls.append(CockpitOpenCall(path: path, target: target))
        lock.unlock()
    }

    /// Records the terminal address and answers the honest report.
    public func focusTerminal(tty: String?, pid: UInt32?, remoteHost: String?) async throws -> TerminalFocusOutcome {
        lock.lock()
        history.append("terminal.focus")
        scriptedTerminalCalls.append(CockpitTerminalCall(tty: tty, pid: pid, remoteHost: remoteHost))
        lock.unlock()
        return TerminalFocusOutcome(sessionTargeted: tty != nil, terminalId: "scripted", note: nil)
    }

    /// Records the pin correction and flips the scripted applied verdict.
    public func pinSession(platform: String, conversationId: String, repo: String) async throws -> Bool {
        lock.lock()
        history.append("learning.correct")
        scriptedPinCalls.append(CockpitPinCall(platform: platform, conversationId: conversationId, repo: repo))
        let applied = pinApplied
        lock.unlock()
        return applied
    }

    /// Returns the scripted catalogue and records the read.
    public func listArtifacts(limit: UInt32) async throws -> [ArtifactSummary] {
        lock.lock()
        history.append("artifact.list")
        let staged = artifacts
        lock.unlock()
        return staged
    }

    /// The scripted artifact catalogue `listArtifacts` returns (M93 T1).
    public func seed(artifacts: [ArtifactSummary]) {
        lock.lock()
        self.artifacts = artifacts
        lock.unlock()
    }

    /// The verdict `pinSession` reports (tests script the refusal path).
    public func seed(pinApplied: Bool) {
        lock.lock()
        self.pinApplied = pinApplied
        lock.unlock()
    }

    /// Stages the `repo.mute` failure the M124 T2 rollback tests drive
    /// (`nil` clears it — the write records normally again).
    public func seed(muteError: BraidClientError?) {
        lock.lock()
        self.muteError = muteError
        lock.unlock()
    }

    /// The scripted artifact catalogue.
    private var artifacts: [ArtifactSummary] = []
    /// The verdict the scripted pin correction reports.
    private var pinApplied = true
    /// The scripted session-detail answers (M95). (M118 repair: the
    /// argument order matches the generated twins' init signatures.)
    private var timeline = SessionTimelineResult(open_turn: nil, ring_cap: 32, turns: [])
    private var archiveApplied = true
    private var worktree = WorktreeEntry(
        branch: "scripted", detached: false, head_sha: "0000000",
        is_main: false, name: "scripted", path: "/tmp/scripted-worktree",
        prunable: false
    )
    private var applyResult = ArtifactApplyResult(
        applied: false, base_sha: nil, branch: nil, diff_stat: nil,
        head_sha: nil, plan: [], worktree_path: nil
    )
    private var applyError: BraidClientError?
    private var pack = PackBuildResult(
        content: "", excluded_count: 0, file_count: 0, sha256: ""
    )
    private var scriptedTimelineCalls: [(id: String, limit: UInt32?)] = []
    private var scriptedArchiveCalls: [String] = []
    private var scriptedWorktreeCalls: [CockpitWorktreeCall] = []
    private var scriptedApplyCalls: [ArtifactApplyParams] = []
    private var scriptedPackCalls: [CockpitPackCall] = []
    /// The recorded cockpit action calls (guarded by `lock`).
    private var scriptedFocusCalls: [CockpitFocusCall] = []
    private var scriptedOpenCalls: [CockpitOpenCall] = []
    private var scriptedTerminalCalls: [CockpitTerminalCall] = []
    private var scriptedPinCalls: [CockpitPinCall] = []

    // MARK: Session detail (M95)

    /// Stages the timeline `sessionTimeline` returns (M95 T1).
    public func seed(timeline: SessionTimelineResult) {
        lock.lock()
        self.timeline = timeline
        lock.unlock()
    }

    /// Stages the verdict `archiveSession` reports (tests script the
    /// unknown-id path).
    public func seed(archiveApplied: Bool) {
        lock.lock()
        self.archiveApplied = archiveApplied
        lock.unlock()
    }

    /// Stages the worktree `createWorktree` answers.
    public func seed(worktree: WorktreeEntry) {
        lock.lock()
        self.worktree = worktree
        lock.unlock()
    }

    /// Stages the apply `applyArtifact` answers (plan or branch).
    public func seed(applyResult: ArtifactApplyResult) {
        lock.lock()
        self.applyResult = applyResult
        lock.unlock()
    }

    /// Stages the pack `buildPack` answers.
    public func seed(pack: PackBuildResult) {
        lock.lock()
        self.pack = pack
        lock.unlock()
    }

    /// Arms the apply/pack failures the honest error paths script.
    public func seed(applyError: BraidClientError) {
        lock.lock()
        self.applyError = applyError
        lock.unlock()
    }

    public func sessionTimeline(id: String, limit: UInt32?) async throws -> SessionTimelineResult {
        lock.lock()
        history.append("session.timeline")
        scriptedTimelineCalls.append((id: id, limit: limit))
        let staged = timeline
        lock.unlock()
        return staged
    }

    public func archiveSession(id: String) async throws -> Bool {
        lock.lock()
        history.append("session.archive")
        scriptedArchiveCalls.append(id)
        let applied = archiveApplied
        lock.unlock()
        return applied
    }

    public func createWorktree(
        repoPath: String, branch: String, parentDir: String?
    ) async throws -> WorktreeEntry {
        lock.lock()
        history.append("worktree.create")
        scriptedWorktreeCalls.append(CockpitWorktreeCall(repoPath: repoPath, branch: branch, parentDir: parentDir))
        let staged = worktree
        lock.unlock()
        return staged
    }

    public func applyArtifact(_ params: ArtifactApplyParams) async throws -> ArtifactApplyResult {
        lock.lock()
        history.append("artifact.apply")
        scriptedApplyCalls.append(params)
        let error = applyError
        lock.unlock()
        if let error {
            throw error
        }
        lock.lock()
        let staged = applyResult
        lock.unlock()
        return staged
    }

    public func buildPack(repoPath: String, maxTokens: UInt32?) async throws -> PackBuildResult {
        lock.lock()
        history.append("pack.build")
        scriptedPackCalls.append(CockpitPackCall(repoPath: repoPath, maxTokens: maxTokens))
        let staged = pack
        lock.unlock()
        return staged
    }

    /// The scripted mute windows (tests assert the honest mute state).
    public var mutes: [String: UInt64] {
        lock.lock()
        defer { lock.unlock() }
        return muteWindows
    }

    /// The recorded `tab.focus` calls, in order (M93 T2 wire pinning).
    public var focusCalls: [CockpitFocusCall] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedFocusCalls
    }

    /// The recorded `repo.open` calls, in order.
    public var openCalls: [CockpitOpenCall] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedOpenCalls
    }

    /// The recorded `terminal.focus` addresses, in order.
    public var terminalCalls: [CockpitTerminalCall] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedTerminalCalls
    }

    /// The recorded `learning.correct` pin corrections, in order.
    public var pinCalls: [CockpitPinCall] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedPinCalls
    }

    /// The recorded `session.timeline` reads, in order (M95 T1).
    public var timelineCalls: [(id: String, limit: UInt32?)] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedTimelineCalls
    }

    /// The recorded `session.archive` ids, in order.
    public var archiveCalls: [String] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedArchiveCalls
    }

    /// The recorded `worktree.create` calls, in order.
    public var worktreeCalls: [CockpitWorktreeCall] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedWorktreeCalls
    }

    /// The recorded `artifact.apply` params, in order.
    public var applyCalls: [ArtifactApplyParams] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedApplyCalls
    }

    /// The recorded `pack.build` calls, in order.
    public var packCalls: [CockpitPackCall] {
        lock.lock()
        defer { lock.unlock() }
        return scriptedPackCalls
    }

    public func close() async {
        lock.lock()
        let continuations = Array(updateContinuations.values)
        updateContinuations.removeAll()
        lock.unlock()
        for continuation in continuations {
            continuation.finish()
        }
    }

    /// Monotonic seq for the scripted updates (guarded by the caller's lock).
    private var scriptedSeq: UInt64 = 0

    private func nextSeq() -> UInt64 {
        scriptedSeq += 1
        return scriptedSeq
    }
}

/// One recorded `tab.focus` call (the fake's stand-in for the wire frame).
public struct CockpitFocusCall: Equatable, Sendable {
    public let browser: String
    public let profileId: String?
    public let windowId: Int64
    public let tabId: Int64

    public init(browser: String, profileId: String?, windowId: Int64, tabId: Int64) {
        self.browser = browser
        self.profileId = profileId
        self.windowId = windowId
        self.tabId = tabId
    }
}

/// One recorded `repo.open` call.
public struct CockpitOpenCall: Equatable, Sendable {
    public let path: String
    public let target: RepoOpenTarget

    public init(path: String, target: RepoOpenTarget) {
        self.path = path
        self.target = target
    }
}

/// One recorded `terminal.focus` address.
public struct CockpitTerminalCall: Equatable, Sendable {
    public let tty: String?
    public let pid: UInt32?
    public let remoteHost: String?

    public init(tty: String?, pid: UInt32?, remoteHost: String?) {
        self.tty = tty
        self.pid = pid
        self.remoteHost = remoteHost
    }
}

/// One recorded `learning.correct` pin correction.
public struct CockpitPinCall: Equatable, Sendable {
    public let platform: String
    public let conversationId: String
    public let repo: String

    public init(platform: String, conversationId: String, repo: String) {
        self.platform = platform
        self.conversationId = conversationId
        self.repo = repo
    }
}


/// One recorded `worktree.create` call (the fake's wire stand-in).
public struct CockpitWorktreeCall: Equatable, Sendable {
    public let repoPath: String
    public let branch: String
    public let parentDir: String?

    public init(repoPath: String, branch: String, parentDir: String?) {
        self.repoPath = repoPath
        self.branch = branch
        self.parentDir = parentDir
    }
}

/// One recorded `pack.build` call.
public struct CockpitPackCall: Equatable, Sendable {
    public let repoPath: String
    public let maxTokens: UInt32?

    public init(repoPath: String, maxTokens: UInt32?) {
        self.repoPath = repoPath
        self.maxTokens = maxTokens
    }
}

// MARK: - M156 staged storage answers (the view-model tests' fixtures)

extension BraidClientFake {
    /// The usage answer the storage-pane tests assert against; tests
    /// overwrite the `var` to stage scenarios.
    public var stagedStorageUsage: StorageUsageAnswer {
        get { _stagedStorageUsage }
        set { _stagedStorageUsage = newValue }
    }
    /// M163: the staged delete-all receipt (the tests overwrite it).
    public var stagedWipe: StorageWipeAnswer {
        get { _stagedWipe }
        set { _stagedWipe = newValue }
    }
    public var stagedCleanupApply: StorageCleanupApplyAnswer {
        get { _stagedCleanupApply }
        set { _stagedCleanupApply = newValue }
    }
    public var stagedUndo: StorageUndoAnswer {
        get { _stagedUndo }
        set { _stagedUndo = newValue }
    }
}
