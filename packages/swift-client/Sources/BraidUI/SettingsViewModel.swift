// `SettingsViewModel.swift` — the live pipeline behind the settings
// window (M96 T1, `docs/milestones/M96.md`).
//
// Drives one [`BraidSessionClient`] exactly like the other windows do
// (many front-ends, one brain): the settings window runs its own client
// session, reads the layered describe + the discovery catalogue on start
// and on refresh, and every write re-reads the daemon's describe instead
// of trusting a local flip (INV-15). No timers: the reads ride start,
// explicit refresh and completed writes.

import BraidClient
import Foundation

/// Drives one [`BraidSessionClient`] and publishes the settings state.
@MainActor
public final class SettingsViewModel: ObservableObject {
    /// The derived state the window renders; starts honestly empty.
    @Published public private(set) var state: SettingsState = .empty
    @Published public private(set) var connection: ConnectionState = .idle
    @Published public private(set) var lastError: String?

    /// The selected pane (user-owned; the derivation re-folds on change).
    @Published public var pane: SettingsPane = .general {
        didSet {
            guard pane != oldValue else { return }
            rederive()
        }
    }

    private let client: any BraidSessionClient
    private var describe: ConfigDescribeResult?
    private var repos: [RepoEntry] = []

    public init(client: any BraidSessionClient) {
        self.client = client
    }

    /// Opens the session and loads the settings reads. A failed read
    /// leaves the window honestly disconnected (INV-15) — the panes render
    /// the empty state and the error, never a local guess.
    public func start(clientVersion: String, socketPath: String) async {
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
            try await refresh()
        } catch {
            connection = .failed(SettingsViewModel.describe(error))
            lastError = SettingsViewModel.describe(error)
        }
    }

    /// Re-reads the layered describe and the discovery catalogue (the
    /// window's refresh action and the post-write read-back).
    public func refresh() async {
        do {
            describe = try await client.describeConfiguration()
            repos = (try? await client.listRepos()) ?? []
            rederive()
        } catch {
            lastError = SettingsViewModel.describe(error)
            rederive()
        }
    }

    /// T2's Privacy toggle: writes through the real `config.set` seam and
    /// then re-reads the describe — the pane shows the daemon's answer,
    /// never the local flip (INV-15). A failed write surfaces through
    /// `lastError` and leaves the staged state untouched.
    public func setAutoDownloadZip(_ enabled: Bool) async {
        do {
            _ = try await client.setAutoDownloadZip(enabled)
            await refresh()
        } catch {
            lastError = SettingsViewModel.describe(error)
        }
    }

    /// T1's General pane: the favorite-editor picker writes through the
    /// same seam; the daemon's `E3003` rejection surfaces through
    /// `lastError` and the read-back keeps the picker honest (INV-15).
    public func setFavoriteEditor(_ id: String) async {
        do {
            _ = try await client.setFavoriteEditor(id)
            await refresh()
        } catch {
            lastError = SettingsViewModel.describe(error)
        }
    }

    /// Tears the session down (idempotent); the window falls back to the
    /// honest empty state.
    public func stop() async {
        await client.close()
        connection = .idle
        describe = nil
        repos = []
        rederive()
    }

    private func rederive() {
        state = SettingsStateDerivation.derive(pane: pane, describe: describe, repos: repos)
    }

    /// The error copy the window surfaces (short, technical, English —
    /// the same convention the other view models use).
    private static func describe(_ error: Error) -> String {
        if let clientError = error as? BraidClientError {
            return String(describing: clientError)
        }
        return error.localizedDescription
    }
}
