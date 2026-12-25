//! The `storage.usage` wire result's decode shape (M156): the generated
//! twin's layout, mirrored lean — `snapshot{categories, artifacts,
//! orphan_blobs}`, the policy echo and the pending receipts. `toAnswer()`
//! folds it into the protocol-facing [`StorageUsageAnswer`].

import Foundation

struct StorageUsageResultShape: Codable {
    struct Snapshot: Codable {
        let categories: [StorageCategoryUsage]
        let artifacts: [StorageArtifactFact]
        let orphanBlobs: [String]

        enum CodingKeys: String, CodingKey {
            case categories, artifacts
            case orphanBlobs = "orphan_blobs"
        }
    }

    struct Policy: Codable {
        let artifactsKeepDays: UInt32
        let artifactsMaxTotalMb: UInt32
        let artifactsAppliedOnly: Bool

        enum CodingKeys: String, CodingKey {
            case artifactsKeepDays = "artifacts_keep_days"
            case artifactsMaxTotalMb = "artifacts_max_total_mb"
            case artifactsAppliedOnly = "artifacts_applied_only"
        }
    }

    let snapshot: Snapshot
    let policy: Policy
    let undoWindowMs: UInt64
    let pending: [StoragePendingCleanup]

    enum CodingKeys: String, CodingKey {
        case snapshot, policy, pending
        case undoWindowMs = "undo_window_ms"
    }

    /// Folds into the protocol-facing answer (the orphan count is the
    /// honest number the pane summarizes; the blob hashes never leave the
    /// daemon — INV-11).
    func toAnswer() -> StorageUsageAnswer {
        StorageUsageAnswer(
            categories: snapshot.categories,
            artifacts: snapshot.artifacts,
            orphanBlobCount: snapshot.orphanBlobs.count,
            artifactsKeepDays: policy.artifactsKeepDays,
            artifactsMaxTotalMb: policy.artifactsMaxTotalMb,
            artifactsAppliedOnly: policy.artifactsAppliedOnly,
            undoWindowMs: undoWindowMs,
            pending: pending)
    }
}
