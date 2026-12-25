//! The M156 storage pane's view model (`docs/milestones/M156.md` T1/T2):
//! the daemon calls over the real AF_UNIX seam — the usage read, the
//! cleanup preview/apply/undo — with the INV-15 re-read-after-write (an
//! apply or undo re-fetches the usage before the pane renders).

import Foundation
import BraidClient

@MainActor
public final class StorageViewModel: ObservableObject {
    private let client: any BraidSessionClient
    @Published public private(set) var state: StorageState = .empty
    @Published public private(set) var lastError: String?

    public init(client: any BraidSessionClient) {
        self.client = client
    }

    /// The usage read (the pane's refresh): the wire answer folds through
    /// the pure derivation so the pane renders one shape (INV-15: the
    /// category rows are the daemon's, unknown names render raw).
    public func refresh() async {
        do {
            let usage = try await client.storageUsage()
            let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
            let plan = try await client.storageCleanupPreview()
            state = StorageStateDerivation.state(
                categoryNames: usage.categories.map {
                    ($0.category, $0.bytes, $0.items, $0.oldestAgeMs, $0.newestAgeMs)
                },
                artifactCount: usage.artifacts.count,
                orphanBlobCount: usage.orphanBlobCount,
                policyArtifactsKeepDays: usage.artifactsKeepDays,
                policyArtifactsMaxTotalMb: usage.artifactsMaxTotalMb,
                policyAppliedOnly: usage.artifactsAppliedOnly,
                reclaimableBytes: plan.reclaimableBytes,
                consentRequiredBytes: plan.consentRequiredBytes,
                undoWindowMs: usage.undoWindowMs,
                pending: usage.pending.map {
                    PendingCleanupRow(token: $0.token, deadlineMs: $0.deadlineMs,
                                      stagedBlobs: $0.stagedBlobs,
                                      discardedArtifacts: $0.discardedArtifacts,
                                      reclaimedBytes: $0.reclaimedBytes)
                },
                nowMs: nowMs)
            lastError = nil
        } catch {
            lastError = String(describing: error)
        }
    }

    /// The one-click cleanup (T1). When the plan carries consent-gated
    /// bytes the caller must have asked the user first (A1) — the flag
    /// rides verbatim and the daemon re-checks fail-closed.
    public func applyCleanup(consent: Bool) async {
        do {
            _ = try await client.storageCleanupApply(consent: consent)
            // INV-15: the answer is the receipt; the view re-reads the
            // usage so the numbers and the pending rows never diverge.
            await refresh()
        } catch {
            lastError = String(describing: error)
        }
    }

    /// The undo window's restore (T1), then the re-read (INV-15).
    public func undo(token: String) async {
        do {
            _ = try await client.storageUndo(token: token)
            await refresh()
        } catch {
            lastError = String(describing: error)
        }
    }
}
