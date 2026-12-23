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
    private var catalogue: PlatformCatalogueResult?
    private var policies: NotificationPoliciesResult?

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

    /// Re-reads the layered describe, the discovery catalogue, the platform
    /// catalogue and the policy preview (the window's refresh action and
    /// the post-write read-back). A catalogue/preview read failure degrades
    /// that surface to `nil` honestly — the panes render the honest empty
    /// state instead of a stale copy (INV-15); the describe failure keeps
    /// the whole window's error surface.
    public func refresh() async {
        do {
            describe = try await client.describeConfiguration()
        } catch {
            lastError = SettingsViewModel.describe(error)
            describe = nil
        }
        repos = (try? await client.listRepos()) ?? []
        catalogue = try? await client.platformCatalogue()
        policies = try? await client.notificationPolicies()
        rederive()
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

    /// M100 T3's Spotlight toggle (`docs/milestones/M100.md`): writes
    /// through the same `config.set` seam and re-reads the describe; the
    /// caller hands the write to the donation engine's `refresh()` so the
    /// index resyncs against the daemon's answer (off wipes exactly once,
    /// A2).
    public func setSpotlightIndexing(_ enabled: Bool) async {
        do {
            _ = try await client.setSpotlightIndexing(enabled)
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

    /// T2's per-root depth/ignore editing (M96 T2 slice 2, the new
    /// `config.root_options.set` write seam): the write persists through
    /// the M14 v2 projection and the read-back re-derives the Repositories
    /// pane from the daemon's describe — never the local flip (INV-15).
    /// `depth: nil` lifts the per-root bound (the M66 default).
    public func setRootOptions(root: String, depth: UInt32?, ignore: [String]) async {
        do {
            _ = try await client.setRootOptions(root: root, depth: depth, ignore: ignore)
            await refresh()
        } catch {
            lastError = SettingsViewModel.describe(error)
        }
    }

    /// The Editors & Terminals pane's terminal picker (M96 T2 slice 2, the
    /// M57 seam): an unknown registry id is the daemon's coded `E3003`
    /// rejection; the read-back keeps the picker honest (INV-15).
    public func setTerminal(_ id: String) async {
        do {
            _ = try await client.setTerminal(id)
            await refresh()
        } catch {
            lastError = SettingsViewModel.describe(error)
        }
    }

    /// The Notifications pane's focused-tab delivery toggle (M96 T2 slice
    /// 2): the M110 legacy-equivalent policy derives from the flag, so the
    /// write re-reads the describe AND the policy preview (INV-15).
    public func setNotifyWhenFocused(_ enabled: Bool) async {
        do {
            _ = try await client.setNotifyWhenFocused(enabled)
            await refresh()
        } catch {
            lastError = SettingsViewModel.describe(error)
        }
    }

    /// Slice 3 (T3: "Search within settings"): the search hits for one
    /// query, folded from the answers the window already holds — no daemon
    /// round trip per keystroke (the pure [`SettingsSearchDerivation`]).
    public func searchHits(query: String) -> [SettingsSearchHit] {
        SettingsSearchDerivation.hits(
            query: query,
            describe: describe,
            catalogue: catalogue,
            policies: policies
        )
    }

    /// Slice 3 (T4: "Import/export settings; reset."): the effective
    /// document through the real `config.export` seam — a pure read the
    /// caller saves; a failed export surfaces through `lastError` and
    /// answers `nil` honestly.
    public func exportConfiguration() async -> String? {
        do {
            return try await client.exportConfiguration()
        } catch {
            lastError = SettingsViewModel.describe(error)
            return nil
        }
    }

    /// Slice 3 (T4): imports a document through the real `config.import`
    /// seam and re-reads the describe — the panes show the daemon's answer,
    /// never the local flip (INV-15). A rejected document (the daemon's
    /// coded `E3003`) surfaces through `lastError` and answers `false`.
    public func importConfiguration(_ document: String) async -> Bool {
        do {
            _ = try await client.importConfiguration(document)
            await refresh()
            return true
        } catch {
            lastError = SettingsViewModel.describe(error)
            return false
        }
    }

    /// Slice 3 (T4, the T1 restore-defaults): restores defaults for the
    /// named sections (empty = the whole settings document) through the
    /// real `config.reset` seam and re-reads the describe (INV-15). An
    /// unknown section (the daemon's coded `E3004`) surfaces through
    /// `lastError` and answers `false`.
    public func restoreDefaults(sections: [String]) async -> Bool {
        do {
            _ = try await client.resetConfiguration(sections: sections)
            await refresh()
            return true
        } catch {
            lastError = SettingsViewModel.describe(error)
            return false
        }
    }

    /// Tears the session down (idempotent); the window falls back to the
    /// honest empty state.
    public func stop() async {
        await client.close()
        connection = .idle
        describe = nil
        repos = []
        catalogue = nil
        policies = nil
        rederive()
    }

    private func rederive() {
        state = SettingsStateDerivation.derive(
            pane: pane,
            describe: describe,
            repos: repos,
            catalogue: catalogue,
            policies: policies
        )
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
