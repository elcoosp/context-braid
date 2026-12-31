// `SpotlightViewModel.swift` — the live pipeline behind the Spotlight
// donations (M100 T1/T3, `docs/milestones/M100.md`).
//
// Drives one [`BraidSessionClient`] exactly like the menu bar does (many
// front-ends, one brain): it opens an `app` session at launch, reads the
// daemon-owned `spotlight_indexing` gate through `config.get`, folds the
// dashboard subscription and answers every fold with a donation sync.
// The artifact donations ride the `artifact.list` read the M99 intents
// use, refreshed when the fold's session signature changes (bounded, no
// timer — INV-01/INV-13) and on explicit refresh.
//
// INV-15: the gate is the daemon's value, never a local default — the
// pane's toggle writes through `config.set` and calls `refresh()`, which
// re-reads `config.get` and re-syncs (off ⇒ the engine wipes exactly
// once, A2). A failed sync surfaces through `lastError`; the local diff
// state never advances past a refused index call.

import BraidClient
import Foundation
import SwiftUI

@MainActor
public final class SpotlightViewModel: ObservableObject {
    /// The daemon-owned gate (INV-15: what `config.get` answered).
    @Published public private(set) var enabled = false
    @Published public private(set) var connection: ConnectionState = .idle
    @Published public private(set) var lastError: String?

    private let client: any BraidSessionClient
    private let engine: SpotlightIndexer
    private var feedTask: Task<Void, Never>?
    private var payload: DashboardPayload?
    private var artifacts: [ArtifactSummary] = []
    /// The artifact list refresh guard: the projects + announced artifact
    /// counts the last read answered (bounded re-reads, INV-13).
    private var artifactSignature: String?
    private var activeSocketPath: String?
    private var clientVersion: String = SpotlightViewModel.defaultClientVersion

    public init(client: any BraidSessionClient, engine: SpotlightIndexer) {
        self.client = client
        self.engine = engine
    }

    deinit {
        feedTask?.cancel()
    }

    /// Opens the session, reads the honest gate, lists the artifacts,
    /// subscribes and syncs donations until cancelled. A failed read
    /// leaves the pipeline honestly disconnected (INV-15) — nothing is
    /// donated on a guess.
    public func start(clientVersion: String, socketPath: String) async {
        activeSocketPath = socketPath
        self.clientVersion = clientVersion
        connection = .connecting
        do {
            let capabilities = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            if let verdict = capabilities.compatibility, verdict.status != .ok {
                connection = .degraded(reason: verdict.reason)
            } else {
                connection = .live
            }
            // T3: the gate is the daemon's honest value.
            let config = try await client.getConfiguration()
            enabled = config.spotlight_indexing ?? false
            await readArtifacts()
            await syncDonations()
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
        } catch {
            connection = .failed(SpotlightViewModel.describe(error))
            lastError = SpotlightViewModel.describe(error)
        }
    }

    /// Tears the session down (idempotent).
    public func stop() async {
        feedTask?.cancel()
        feedTask = nil
        await client.unsubscribeDashboard()
        await client.close()
        connection = .idle
        payload = nil
    }

    /// Re-reads the gate and the artifact list, then re-syncs (the
    /// settings pane's post-toggle read-back and manual refresh).
    public func refresh() async {
        if case .failed = connection {
            await restart()
            return
        }
        do {
            let config = try await client.getConfiguration()
            enabled = config.spotlight_indexing ?? false
            artifactSignature = nil
            await readArtifacts()
            await syncDonations()
        } catch {
            lastError = SpotlightViewModel.describe(error)
        }
    }

    /// The toggle the settings pane drives: write through the real
    /// `config.set` seam, then re-read the daemon's view (INV-15 — the
    /// published gate never trusts the local flip).
    public func setEnabled(_ enabled: Bool) async {
        do {
            _ = try await client.setSpotlightIndexing(enabled)
            lastError = nil
            await refresh()
        } catch {
            lastError = SpotlightViewModel.describe(error)
        }
    }

    /// One folded update: keep the payload, re-read the artifact list
    /// when the session signature changed (a new artifact announcement),
    /// and answer with a donation sync (the engine is the no-op guard).
    private func apply(update: DashboardUpdate) {
        payload = update.payload
        let signature = Self.signature(of: payload)
        let signatureChanged = signature != artifactSignature
        Task { [weak self] in
            guard let self else { return }
            if signatureChanged {
                await self.readArtifacts()
            }
            await self.syncDonations()
        }
    }

    private func readArtifacts() async {
        artifacts = (try? await client.listArtifacts(limit: 100)) ?? []
        artifactSignature = Self.signature(of: payload)
    }

    private func syncDonations() async {
        guard let payload else { return }
        do {
            _ = try await engine.sync(
                dashboard: payload, artifacts: artifacts, enabled: enabled
            )
            lastError = nil
        } catch {
            lastError = SpotlightViewModel.describe(error)
        }
    }

    private func restart() async {
        guard let socketPath = activeSocketPath else { return }
        await stop()
        await start(clientVersion: clientVersion, socketPath: socketPath)
    }

    /// The bounded artifact re-read guard: projects and the announced
    /// artifact counts (a new capture changes the sum; a re-fold does not).
    static func signature(of payload: DashboardPayload?) -> String {
        let sessions = payload?.sessions ?? []
        let artifactSum = sessions.reduce(0) { $0 + Int($1.artifact_count) }
        return "\(payload?.projects.count ?? 0)|\(sessions.count)|\(artifactSum)"
    }

    /// The version the app hands `start` (mirrors `ContextBraidApp`).
    public static let defaultClientVersion = BraidAppIdentity.version

    /// The bounded error description (the ViewModel idiom).
    static func describe(_ error: Error) -> String {
        String(describing: error)
    }
}
