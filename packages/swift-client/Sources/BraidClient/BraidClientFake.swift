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
    private let lock = NSLock()
    private var capabilities: SessionCapabilities?
    private var dashboard: DashboardPayload
    private var configuration: ConfigGetResult
    private var muteWindows: [String: UInt64] = [:]
    private var updateContinuations: [UUID: AsyncStream<DashboardUpdate>.Continuation] = [:]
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
            paused: false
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
        let staged = dashboard
        lock.unlock()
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

    // MARK: Config + toggles (M92 T2/T3)

    public func getConfiguration() async throws -> ConfigGetResult {
        lock.lock()
        history.append("config.get")
        let staged = configuration
        lock.unlock()
        return staged
    }

    /// Arms (or clears, `durationMs == 0`) the scripted mute window and
    /// returns it — the fake's stand-in for the daemon's effective
    /// `muted_until_ms`.
    public func muteRepo(name: String, durationMs: UInt64) async throws -> UInt64 {
        lock.lock()
        history.append("repo.mute")
        let until: UInt64 = durationMs == 0 ? 0 : 1_766_000_000_000 + durationMs
        muteWindows[name] = until
        lock.unlock()
        return until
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
            paused: paused
        )
        lock.unlock()
    }

    /// The scripted mute windows (tests assert the honest mute state).
    public var mutes: [String: UInt64] {
        lock.lock()
        defer { lock.unlock() }
        return muteWindows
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
