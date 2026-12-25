//! The M156 storage view state (`docs/milestones/M156.md` T1): the pure
//! derivations the Settings window's storage pane renders — per-category
//! rows (sizes, ages, policy echo), the cleanup plan's A1 consent split
//! and the pending cleanup receipts. Sans-IO by the M96 convention: the
//! state folds the daemon's `storage.usage` / `storage.cleanup.preview`
//! answers; the view model drives the client (CI-run tests pin both).

import Foundation

/// One storage category's view row (T1: "sizes, ages, and policies").
public struct StorageCategoryRow: Equatable, Sendable {
    public let category: String
    public let bytes: UInt64
    public let items: Int
    public let oldestAgeMs: UInt64?
    public let newestAgeMs: UInt64?
    public let policy: String

    public init(category: String, bytes: UInt64, items: Int,
                oldestAgeMs: UInt64?, newestAgeMs: UInt64?, policy: String) {
        self.category = category
        self.bytes = bytes
        self.items = items
        self.oldestAgeMs = oldestAgeMs
        self.newestAgeMs = newestAgeMs
        self.policy = policy
    }
}

/// One pending cleanup receipt (the undo window's live rows).
public struct PendingCleanupRow: Equatable, Sendable {
    public let token: String
    public let deadlineMs: UInt64
    public let stagedBlobs: Int
    public let discardedArtifacts: Int
    public let reclaimedBytes: UInt64

    public init(token: String, deadlineMs: UInt64, stagedBlobs: Int,
                discardedArtifacts: Int, reclaimedBytes: UInt64) {
        self.token = token
        self.deadlineMs = deadlineMs
        self.stagedBlobs = stagedBlobs
        self.discardedArtifacts = discardedArtifacts
        self.reclaimedBytes = reclaimedBytes
    }
}

/// The storage pane's state (the usage answer + the preview plan).
public struct StorageState: Equatable, Sendable {
    public let categories: [StorageCategoryRow]
    public let artifactCount: Int
    public let orphanBlobCount: Int
    public let reclaimableBytes: UInt64
    public let consentRequiredBytes: UInt64
    public let undoWindowMs: UInt64
    public let pending: [PendingCleanupRow]

    public init(categories: [StorageCategoryRow], artifactCount: Int, orphanBlobCount: Int,
                reclaimableBytes: UInt64, consentRequiredBytes: UInt64,
                undoWindowMs: UInt64, pending: [PendingCleanupRow]) {
        self.categories = categories
        self.artifactCount = artifactCount
        self.orphanBlobCount = orphanBlobCount
        self.reclaimableBytes = reclaimableBytes
        self.consentRequiredBytes = consentRequiredBytes
        self.undoWindowMs = undoWindowMs
        self.pending = pending
    }

    /// INV-15: the honest empty answer — an empty view is rendered, never
    /// a guessed row.
    public static let empty = StorageState(
        categories: [], artifactCount: 0, orphanBlobCount: 0,
        reclaimableBytes: 0, consentRequiredBytes: 0, undoWindowMs: 0, pending: [])

    /// The one-click apply's gate (A1): a plan holding consent-gated bytes
    /// needs the user's explicit confirmation — the button stays disabled
    /// until the app asks.
    public var requiresConsent: Bool { consentRequiredBytes > 0 }

    /// Whether the apply verb is meaningful at all.
    public var isCleanable: Bool { reclaimableBytes > 0 || consentRequiredBytes > 0 }
}

/// The pure derivations over the daemon's answers (the CI-run test seam).
public enum StorageStateDerivation {
    /// Folds a `storage.usage` result (the generated wire twin's fields)
    /// into the pane state. The category vocabulary is the daemon's — an
    /// unknown category name renders with its raw name, never guessed
    /// (INV-15).
    public static func state(
        categoryNames: [(name: String, bytes: UInt64, items: Int,
                         oldestAgeMs: UInt64?, newestAgeMs: UInt64?)],
        artifactCount: Int,
        orphanBlobCount: Int,
        policyArtifactsKeepDays: UInt32,
        policyArtifactsMaxTotalMb: UInt32,
        policyAppliedOnly: Bool,
        reclaimableBytes: UInt64,
        consentRequiredBytes: UInt64,
        undoWindowMs: UInt64,
        pending: [PendingCleanupRow],
        nowMs: UInt64
    ) -> StorageState {
        let policyByCategory: [String: String] = [
            "artifacts":
                "keep \(policyArtifactsKeepDays) d, cap \(policyArtifactsMaxTotalMb) MB, applied-only \(policyAppliedOnly)",
            "worktrees": "report-only (remove via worktree actions)",
            "logs": "capped by [logs].max_total_mb",
            "caches": "capped by the chart cache",
            "database": "reclaimed by `braid db vacuum`",
        ]
        let rows = categoryNames.map { entry in
            StorageCategoryRow(
                category: entry.name,
                bytes: entry.bytes,
                items: entry.items,
                oldestAgeMs: entry.oldestAgeMs,
                newestAgeMs: entry.newestAgeMs,
                policy: policyByCategory[entry.name] ?? "—")
        }
        return StorageState(
            categories: rows,
            artifactCount: artifactCount,
            orphanBlobCount: orphanBlobCount,
            reclaimableBytes: reclaimableBytes,
            consentRequiredBytes: consentRequiredBytes,
            undoWindowMs: undoWindowMs,
            pending: pending)
    }

    /// The human byte rendering (the pane's one formatter — B/K/M/G with
    /// one decimal, deterministic for the tests).
    public static func bytes(_ value: UInt64) -> String {
        let kb = 1024.0, mb = kb * 1024.0, gb = mb * 1024.0
        let v = Double(value)
        switch v {
        case ..<kb: return "\(value) B"
        case ..<mb: return String(format: "%.1f KB", v / kb)
        case ..<gb: return String(format: "%.1f MB", v / mb)
        default: return String(format: "%.1f GB", v / gb)
        }
    }

    /// The undo window countdown for one pending receipt ("restorable for
    /// N min"); past the deadline the honest "purging" (INV-15).
    public static func undoCountdown(deadlineMs: UInt64, nowMs: UInt64) -> String {
        let remaining = Int64(deadlineMs) - Int64(nowMs)
        guard remaining > 0 else { return "purging" }
        let minutes = remaining / 60_000
        if minutes >= 1 { return "restorable for \(minutes) min" }
        return "restorable for \(max(0, remaining / 1_000)) s"
    }
}
