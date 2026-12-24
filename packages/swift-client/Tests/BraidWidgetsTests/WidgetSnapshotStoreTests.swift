// `WidgetSnapshotStoreTests.swift` — the App Group snapshot cache's
// contract (`docs/milestones/M118.md` T1: "reading from a shared App
// Group snapshot written by the app"):
//
// - the write is atomic (the reader never observes a torn file);
// - a missing file reads `nil` (honest emptiness — INV-15), never an
//   error the widget surfaces as a fake state;
// - a corrupt file reads `nil` the same way;
// - a snapshot written by a NEWER schema is refused (an old extension
//   must not render a shape it cannot read).

import Foundation
import XCTest

@testable import BraidWidgets

final class WidgetSnapshotStoreTests: XCTestCase {
    private var directory: URL!

    override func setUpWithError() throws {
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("braid-widget-store-\(UUID().uuidString)")
        try FileManager.default.createDirectory(
            at: directory, withIntermediateDirectories: true
        )
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func sampleSnapshot(revision: UInt64 = 1) -> WidgetSnapshot {
        WidgetSnapshot(
            schemaVersion: WidgetSnapshot.schemaVersion,
            revision: revision,
            generatedAtMs: 1_000,
            paused: false,
            privacyRedacted: false,
            repoCount: 1,
            workingCount: 1,
            completedCount: 0,
            attentionCount: 2,
            items: [],
            inbox: []
        )
    }

    /// Write → read round-trips through the real file seam (the JSON
    /// payload is the App Group contract between the app and the widget).
    func testWriteThenReadRoundTrips() throws {
        let store = WidgetSnapshotStore(directory: directory)
        let snapshot = sampleSnapshot(revision: 42)
        try store.write(snapshot)
        XCTAssertEqual(try store.read(), snapshot)
    }

    /// An empty directory is the honest "nothing published yet" — `nil`,
    /// not an error (INV-15: the widget shows its disconnected state).
    func testMissingFileReadsNil() throws {
        let store = WidgetSnapshotStore(directory: directory)
        XCTAssertNil(try store.read())
    }

    /// A torn/corrupt file reads `nil` — never a half-decoded snapshot
    /// the widget would render as truth (INV-15).
    func testCorruptFileReadsNil() throws {
        let store = WidgetSnapshotStore(directory: directory)
        try Data("not json".utf8).write(to: store.snapshotURL)
        XCTAssertNil(try store.read())
    }

    /// A newer schema version is refused: an old extension reading a new
    /// app's snapshot must not render unknown fields as if it understood
    /// them (INV-15; the schema guards the App Group contract).
    func testNewerSchemaVersionIsRefused() throws {
        let store = WidgetSnapshotStore(directory: directory)
        var snapshot = sampleSnapshot()
        snapshot.schemaVersion = WidgetSnapshot.schemaVersion + 1
        try store.write(snapshot)
        XCTAssertNil(try store.read())
    }

    /// The write replaces the file atomically: the second write wins and
    /// no partial file survives (the store writes via a temp file rename).
    func testSecondWriteReplacesTheFirst() throws {
        let store = WidgetSnapshotStore(directory: directory)
        try store.write(sampleSnapshot(revision: 1))
        try store.write(sampleSnapshot(revision: 2))
        let snapshot = try XCTUnwrap(try store.read())
        XCTAssertEqual(snapshot.revision, 2)
        let contents = try FileManager.default.contentsOfDirectory(atPath: directory.path)
        XCTAssertEqual(contents, [store.snapshotURL.lastPathComponent])
    }

    /// The App Group directory resolves through the system container API
    /// (`FileManager.containerURL`) when the group exists. On this Linux
    /// runner the group container is unavailable — the factory answers
    /// `nil` honestly instead of guessing a path (INV-15; the entitlement
    /// exists only in the signed app+extension bundles).
    func testAppGroupDirectoryIsHonestAboutAbsence() {
        // The default group id the ADR pins; on macOS with the
        // entitlement this yields the real container, elsewhere nil.
        if let url = WidgetSnapshotStore.appGroupDirectory(
            identifier: "group.com.contextbraid"
        ) {
            XCTAssertEqual(url.lastPathComponent, "group.com.contextbraid")
        }
    }
}
