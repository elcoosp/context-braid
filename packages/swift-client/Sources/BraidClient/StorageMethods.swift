//! The M156 `storage.*` answers (`docs/milestones/M156.md`), the
//! hand-mirrored lean twins (the non-projected types ride
//! `BraidModels.swift`'s convention): the fields the storage pane renders
//! — the per-category usage, the A1 consent split and the pending
//! receipts. The generated twins land with the next codegen run.

import Foundation

/// One category's usage line (the view row's source).
public struct StorageCategoryUsage: Codable, Equatable, Sendable {
    public let category: String
    public let bytes: UInt64
    public let items: Int
    public let oldestAgeMs: UInt64?
    public let newestAgeMs: UInt64?

    enum CodingKeys: String, CodingKey {
        case category
        case bytes
        case items
        case oldestAgeMs = "oldest_age_ms"
        case newestAgeMs = "newest_age_ms"
    }
}

/// One artifact fact (the A1 input the pane summarizes).
public struct StorageArtifactFact: Codable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let size: UInt64
    public let ageMs: UInt64
    public let state: String
    public let referencedByActiveSession: Bool

    enum CodingKeys: String, CodingKey {
        case id, name, size, state
        case ageMs = "age_ms"
        case referencedByActiveSession = "referenced_by_active_session"
    }
}

/// One pending cleanup receipt.
public struct StoragePendingCleanup: Codable, Equatable, Sendable {
    public let token: String
    public let deadlineMs: UInt64
    public let stagedBlobs: Int
    public let discardedArtifacts: Int
    public let reclaimedBytes: UInt64

    enum CodingKeys: String, CodingKey {
        case token
        case deadlineMs = "deadline_ms"
        case stagedBlobs = "staged_blobs"
        case discardedArtifacts = "discarded_artifacts"
        case reclaimedBytes = "reclaimed_bytes"
    }
}

/// The `storage.usage` answer (the lean twin).
public struct StorageUsageAnswer: Codable, Equatable, Sendable {
    public let categories: [StorageCategoryUsage]
    public let artifacts: [StorageArtifactFact]
    public let orphanBlobCount: Int
    public let artifactsKeepDays: UInt32
    public let artifactsMaxTotalMb: UInt32
    public let artifactsAppliedOnly: Bool
    public let undoWindowMs: UInt64
    public let pending: [StoragePendingCleanup]

    enum CodingKeys: String, CodingKey {
        case categories, artifacts, pending
        case orphanBlobCount = "orphan_blob_count"
        case artifactsKeepDays = "artifacts_keep_days"
        case artifactsMaxTotalMb = "artifacts_max_total_mb"
        case artifactsAppliedOnly = "artifacts_applied_only"
        case undoWindowMs = "undo_window_ms"
    }
}

/// The `storage.cleanup.preview` answer's plan (the A1 split included).
public struct StorageCleanupPlanAnswer: Codable, Equatable, Sendable {
    public let items: [StoragePlanItem]
    public let reclaimableBytes: UInt64
    public let consentRequiredBytes: UInt64

    enum CodingKeys: String, CodingKey {
        case items
        case reclaimableBytes = "reclaimable_bytes"
        case consentRequiredBytes = "consent_required_bytes"
    }
}

/// One planned item.
public struct StoragePlanItem: Codable, Equatable, Sendable {
    public let category: String
    public let target: String
    public let bytes: UInt64
    public let consentRequired: Bool
    public let reversible: Bool

    enum CodingKeys: String, CodingKey {
        case category, target, bytes
        case consentRequired = "consent_required"
        case reversible
    }
}

/// The `storage.cleanup.apply` answer.
public struct StorageCleanupApplyAnswer: Codable, Equatable, Sendable {
    public let token: String
    public let deadlineMs: UInt64
    public let stagedBlobs: Int
    public let discardedArtifacts: Int
    public let reclaimedBytes: UInt64

    enum CodingKeys: String, CodingKey {
        case token
        case deadlineMs = "deadline_ms"
        case stagedBlobs = "staged_blobs"
        case discardedArtifacts = "discarded_artifacts"
        case reclaimedBytes = "reclaimed_bytes"
    }
}

/// The `storage.undo` answer.
public struct StorageUndoAnswer: Codable, Equatable, Sendable {
    public let restoredBlobs: Int
    public let restoredArtifacts: Int

    enum CodingKeys: String, CodingKey {
        case restoredBlobs = "restored_blobs"
        case restoredArtifacts = "restored_artifacts"
    }
}

/// One wiped category's receipt row (M163 T3, `docs/milestones/M163.md`):
/// the delete-all's "what was deleted" answer.
public struct StorageWipedCategory: Codable, Equatable, Sendable {
    public let category: String
    public let items: UInt64
    public let bytes: UInt64

    enum CodingKeys: String, CodingKey {
        case category, items, bytes
    }
}

/// The `storage.wipe` answer (the lean twin): the per-category receipt and
/// the total bytes the delete-all reclaimed.
public struct StorageWipeAnswer: Codable, Equatable, Sendable {
    public let categories: [StorageWipedCategory]
    public let reclaimedBytes: UInt64

    enum CodingKeys: String, CodingKey {
        case categories
        case reclaimedBytes = "reclaimed_bytes"
    }
}
