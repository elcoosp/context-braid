//! The M163 Privacy pane's "What's stored" view model
//! (`docs/milestones/M163.md` T3): the delete-all the inventory's viewer
//! drives. The usage read reuses the M156 wire answer (one source of
//! truth for the rows); the wipe sends the explicit confirm flag (INV-12:
//! irreversible actions are confirmed first) and re-reads the usage so
//! the numbers never diverge (INV-15).

import Foundation
import BraidClient

/// One "what's stored" row the pane renders (the inventory category, its
/// size and the count the wipe receipt will account for).
public struct WhatsStoredRow: Equatable, Sendable {
    public let category: String
    public let bytes: UInt64
    public let items: Int

    public init(category: String, bytes: UInt64, items: Int) {
        self.category = category
        self.bytes = bytes
        self.items = items
    }
}

/// The delete-all receipt the pane renders after the confirmed wipe.
public struct WhatsStoredReceipt: Equatable, Sendable {
    public let categories: [String]
    public let reclaimedBytes: UInt64
}

/// The Privacy pane's stored-data state (the rows, the destructive
/// action's availability and the honest error surface, INV-15).
public enum WhatsStoredState: Equatable, Sendable {
    case empty
    case loaded(rows: [WhatsStoredRow])
    case wiped(receipt: WhatsStoredReceipt, rows: [WhatsStoredRow])
}

@MainActor
public final class WhatsStoredViewModel: ObservableObject {
    private let client: any BraidSessionClient
    @Published public private(set) var state: WhatsStoredState = .empty
    @Published public private(set) var lastError: String?
    /// The user's confirmed intent; the view model sends the flag only
    /// after the dialog set it (INV-12 — the daemon re-checks fail-closed).
    @Published public private(set) var wipeInFlight: Bool = false

    public init(client: any BraidSessionClient) {
        self.client = client
    }

    /// The "what's stored" read (the viewer's refresh source).
    public func refresh() async {
        do {
            let usage = try await client.storageUsage()
            state = .loaded(
                rows: usage.categories.map {
                    WhatsStoredRow(category: $0.category, bytes: $0.bytes, items: $0.items)
                }
            )
            lastError = nil
        } catch {
            lastError = String(describing: error)
        }
    }

    /// The confirmed delete-all (T3): the flag rides verbatim, the receipt
    /// becomes the rendered answer, and the usage re-read keeps the viewer
    /// honest (INV-15).
    public func deleteAll() async {
        wipeInFlight = true
        defer { wipeInFlight = false }
        do {
            let answer = try await client.storageWipe(confirm: true)
            let usage = try await client.storageUsage()
            state = .wiped(
                receipt: WhatsStoredReceipt(
                    categories: answer.categories.map { $0.category },
                    reclaimedBytes: answer.reclaimedBytes
                ),
                rows: usage.categories.map {
                    WhatsStoredRow(category: $0.category, bytes: $0.bytes, items: $0.items)
                }
            )
            lastError = nil
        } catch {
            lastError = String(describing: error)
        }
    }
}
