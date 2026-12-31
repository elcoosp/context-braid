// `MenuBarViewModel.swift` — the live pipeline behind the menu bar (M92
// T3, `docs/milestones/M92.md`).
//
// Drives one [`BraidSessionClient`] exactly like `DashboardViewModel`
// does, then projects every folded update through
// `MenuBarStateDerivation` synchronously on the main actor: a feed
// delivery becomes the derived state in the same turn, with no animation
// and no timer — the p95 < 100 ms icon budget (A1) is the derivation cost
// (budget-pinned by `MenuBarStateTests`) plus AppKit's immediate status
// re-render. Reduce Motion and the system menu-bar auto-hide need nothing
// from this layer: the icon changes instantly, and no animation runs on
// the view side (T3).
//
// INV-15: every state is honest — `disconnected` while no session is
// live, the pause gate is the daemon's (`config.get`, M92 read side), a
// toggle failure surfaces through `lastError` instead of flipping local
// state.

import BraidClient
import Foundation
import SwiftUI

/// Drives one [`BraidSessionClient`] and publishes the menu bar state.
@MainActor
public final class MenuBarViewModel: ObservableObject {
    /// The derived state the `MenuBarExtra` renders; starts honestly
    /// disconnected with an empty dashboard.
    @Published public private(set) var state: MenuBarState
    @Published public private(set) var connection: ConnectionState = .idle
    @Published public private(set) var lastError: String?
    /// M117 T1 (`docs/milestones/M117.md`): the attention inbox's pending
    /// count (new + seen) — the menu-bar count and the Dock badge render
    /// this. The initial value comes from the `inbox.list` snapshot, the
    /// refreshes ride the `inbox.changed` push (INV-04: the push is the
    /// delta, the read is the snapshot) — no poll. Zero stays zero: the
    /// surfaces hide instead of showing an empty badge.
    @Published public private(set) var inboxCount: UInt64 = 0

    /// The layout density (T4). Compact until the M96 settings window
    /// persists a user choice.
    public var density: MenuBarDensity {
        didSet {
            guard density != oldValue else { return }
            rederive()
        }
    }

    /// The epoch-ms provider (injected so tests are deterministic).
    private let nowMs: @Sendable () -> UInt64
    private let client: any BraidSessionClient
    private var feedTask: Task<Void, Never>?
    private var inboxTask: Task<Void, Never>?
    private var payload: DashboardPayload?
    private var paused = false
    private var activeSocketPath: String?

    public init(
        client: any BraidSessionClient,
        density: MenuBarDensity = .compact,
        nowMs: @escaping @Sendable () -> UInt64 = {
            UInt64(Date().timeIntervalSince1970 * 1000)
        }
    ) {
        self.client = client
        self.density = density
        self.nowMs = nowMs
        state = MenuBarStateDerivation.derive(
            payload: DashboardPayload(projects: [], sessions: nil),
            connection: .idle,
            paused: false,
            nowMs: nowMs(),
            density: density
        )
    }

    deinit {
        feedTask?.cancel()
        inboxTask?.cancel()
    }

    /// Opens the session, reads the honest pause gate, subscribes and
    /// keeps deriving until cancelled. The reconnect/backoff contract
    /// lives in `BraidClient.connect`; an exhausted attempt leaves the
    /// menu bar honestly disconnected (INV-15).
    public func start(clientVersion: String, socketPath: String) async {
        activeSocketPath = socketPath
        connection = .connecting
        rederive()
        do {
            let capabilities = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            if let verdict = capabilities.compatibility, verdict.status != .ok {
                connection = .degraded(reason: verdict.reason)
            } else {
                connection = .live
            }
            // The pause gate is the daemon's, never a local default (INV-15).
            let config = try await client.getConfiguration()
            paused = config.paused ?? false
            rederive()
            let updates = try await client.subscribeDashboard(includeSnapshot: true)
            var iterator = updates.makeAsyncIterator()
            if let first = await iterator.next() {
                apply(update: first)
            }
            feedTask = Task { [weak self] in
                while let update = await iterator.next() {
                    self?.apply(update: update)
                }
            }
            // M117 T1: the attention-inbox count — the snapshot first, then
            // the push deltas. A failure degrades honestly (the count stays
            // at its last value; a pre-M116 daemon answers `E3002` on the
            // read and the surfaces simply never light up).
            if let snapshot = try? await client.listInbox() {
                inboxCount = snapshot.counts.pending
            }
            let changes = try await client.subscribeInboxChanges()
            inboxTask = Task { [weak self] in
                for await change in changes {
                    self?.inboxCount = change.counts.pending
                }
            }
        } catch {
            connection = .failed(MenuBarViewModel.describe(error))
            lastError = MenuBarViewModel.describe(error)
            rederive()
        }
    }

    /// Tears the session down (idempotent); the icon falls back to
    /// `.disconnected` honestly and the inbox count clears (no session,
    /// no honest count).
    public func stop() async {
        feedTask?.cancel()
        feedTask = nil
        inboxTask?.cancel()
        inboxTask = nil
        inboxCount = 0
        await client.unsubscribeDashboard()
        await client.close()
        connection = .idle
        payload = nil
        rederive()
    }

    /// T2: the "Pause ContextBraid" quick toggle. Sends the v1 shim line
    /// (the M91 write seam) and then re-reads the daemon's view — the
    /// icon never trusts a local flip (INV-15). Reconnects first when the
    /// session died, so the toggle works from the disconnected state too.
    public func togglePause() async {
        do {
            if case .failed = connection { await restart() }
            guard case .live = connection else {
                lastError = "not connected"
                return
            }
            guard let socketPath = activeSocketPath else {
                lastError = "no socket path"
                return
            }
            try await client.setNotificationsPaused(!paused, socketPath: socketPath)
            let config = try await client.getConfiguration()
            paused = config.paused ?? false
            lastError = nil
            rederive()
        } catch {
            lastError = MenuBarViewModel.describe(error)
        }
    }

    /// T2: the per-workspace mute quick toggle — arms an 8 h window (or
    /// clears it). Returns the effective muted-until epoch-ms.
    @discardableResult
    public func setMuted(_ repo: String, muted: Bool) async -> UInt64? {
        do {
            guard case .live = connection else {
                lastError = "not connected"
                return nil
            }
            let until = try await client.muteRepo(name: repo, durationMs: muted ? 8 * 60 * 60 * 1000 : 0)
            lastError = nil
            rederive()
            return until
        } catch {
            lastError = MenuBarViewModel.describe(error)
            return nil
        }
    }

    /// M125 T1 (`docs/milestones/M125.md`): the disconnected menu bar's
    /// primary remedy — the same restart the app shell drives, reachable
    /// from the popover's honest disconnected section.
    public func reconnect() async {
        await restart()
    }

    private func restart() async {
        guard let socketPath = activeSocketPath else { return }
        await stop()
        await start(clientVersion: MenuBarViewModel.defaultClientVersion, socketPath: socketPath)
    }

    /// The version the app hands `start` (mirrors `ContextBraidApp`).
    public static let defaultClientVersion = BraidAppIdentity.version

    /// One folded update: keep the payload, re-derive synchronously (T3).
    private func apply(update: DashboardUpdate) {
        payload = update.payload
        rederive()
    }

    /// The single derivation call every state change funnels through.
    private func rederive() {
        state = MenuBarStateDerivation.derive(
            payload: payload ?? DashboardPayload(projects: [], sessions: nil),
            connection: connection,
            paused: paused,
            nowMs: nowMs(),
            density: density
        )
    }

    /// One-line error description for the honest failure surfaces.
    private static func describe(_ error: Error) -> String {
        if let clientError = error as? BraidClientError {
            return clientError.description
        }
        return "\(error)"
    }
}
