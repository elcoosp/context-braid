//! The M156 storage pane's state tests (`docs/milestones/M156.md` T1):
//! the pure derivations — the A1 consent split, the byte rendering and
//! the undo countdown — over deterministic fixtures (CI-run).

import XCTest
@testable import BraidUI
import BraidClient

final class StorageStateTests: XCTestCase {
    func testBytesRendering() {
        XCTAssertEqual(StorageStateDerivation.bytes(512), "512 B")
        XCTAssertEqual(StorageStateDerivation.bytes(2_048), "2.0 KB")
        XCTAssertEqual(StorageStateDerivation.bytes(5 * 1024 * 1024), "5.0 MB")
        XCTAssertEqual(StorageStateDerivation.bytes(3 * 1024 * 1024 * 1024), "3.0 GB")
    }

    func testUndoCountdownIsHonest() {
        XCTAssertEqual(
            StorageStateDerivation.undoCountdown(deadlineMs: 120_000, nowMs: 0),
            "restorable for 2 min")
        XCTAssertEqual(
            StorageStateDerivation.undoCountdown(deadlineMs: 5_000, nowMs: 0),
            "restorable for 5 s")
        XCTAssertEqual(
            StorageStateDerivation.undoCountdown(deadlineMs: 1_000, nowMs: 2_000),
            "purging")
    }

    func testConsentGateDisablesTheOneClickApply() throws {
        let state = StorageState(
            categories: [StorageCategoryRow(category: "artifacts", bytes: 1_024, items: 1,
                                            oldestAgeMs: 10, newestAgeMs: 10,
                                            policy: "keep 30 d")],
            artifactCount: 1, orphanBlobCount: 0,
            reclaimableBytes: 0, consentRequiredBytes: 1_024,
            undoWindowMs: 3_600_000,
            pending: [PendingCleanupRow(token: "cu-1-1", deadlineMs: 3_600_000,
                                        stagedBlobs: 1, discardedArtifacts: 1,
                                        reclaimedBytes: 512)])
        XCTAssertTrue(state.requiresConsent, "A1: the apply needs the user's consent")
        XCTAssertTrue(state.isCleanable)
        XCTAssertEqual(state.pending.count, 1)
    }

    func testEmptyStateRendersNothing() {
        let state = StorageState.empty
        XCTAssertFalse(state.isCleanable)
        XCTAssertFalse(state.requiresConsent)
        XCTAssertTrue(state.categories.isEmpty)
    }
}
