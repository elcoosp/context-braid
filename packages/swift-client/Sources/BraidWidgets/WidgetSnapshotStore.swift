// `WidgetSnapshotStore.swift` — the App Group snapshot cache's file seam
// (`docs/milestones/M118.md` T1: "a shared App Group snapshot written by
// the app"). One JSON document in the `group.com.contextbraid`
// container (ADR 0020 App targets: "the app publishes a snapshot cache
// the widget timeline reads") — the app writes it after every fold, the
// widget timelines read it, the widget's buttons write the confirmed
// transitions back.
//
// The reader is honest by construction (INV-15): a missing, torn or
// newer-schema file reads as absent — never a half-state rendered as
// truth. The writer is atomic (write-to-temp + rename) so the reader
// never observes a torn file.

import Foundation

/// The snapshot cache over one directory (the App Group container in
/// the shipped app+extension; an injected directory in tests).
public struct WidgetSnapshotStore: Sendable {
    /// The directory the snapshot document lives in.
    public let directory: URL

    /// The document's fixed name (both sides must agree — it IS the
    /// App Group contract).
    public static let snapshotFileName = "widget-snapshot.json"

    public init(directory: URL) {
        self.directory = directory
    }

    /// The App Group container the ADR pins (`group.com.contextbraid`).
    /// Answers `nil` honestly where the group does not exist (unsigned
    /// builds, non-macOS runners — the container API is Apple-platform
    /// only) — the callers surface the absence instead of guessing a
    /// path. The entitlement exists only in the signed app+extension
    /// bundles (ADR 0020 App targets).
    public static func appGroupDirectory(
        identifier: String = "group.com.contextbraid"
    ) -> URL? {
        #if os(macOS)
        FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: identifier
        )
        #else
        nil
        #endif
    }

    /// The default store for the shipped bundles (nil container → nil
    /// store; the publisher and the provider degrade honestly).
    public static func appGroup() -> WidgetSnapshotStore? {
        appGroupDirectory().map(WidgetSnapshotStore.init(directory:))
    }

    public var snapshotURL: URL {
        directory.appendingPathComponent(Self.snapshotFileName)
    }

    /// Publishes the snapshot atomically (temp file + rename), so a
    /// concurrent widget read never sees a torn document.
    public func write(_ snapshot: WidgetSnapshot) throws {
        let data = try JSONEncoder().encode(snapshot)
        try data.write(to: snapshotURL, options: [.atomic])
    }

    /// Reads the published snapshot. `nil` — not an error — for a
    /// missing file, a corrupt document or a newer schema (INV-15: the
    /// widget shows its honest placeholder state instead).
    public func read() throws -> WidgetSnapshot? {
        guard FileManager.default.fileExists(atPath: snapshotURL.path) else {
            return nil
        }
        let data: Data
        do {
            data = try Data(contentsOf: snapshotURL)
        } catch {
            return nil
        }
        let snapshot = try? JSONDecoder().decode(WidgetSnapshot.self, from: data)
        guard let snapshot, snapshot.schemaVersion <= WidgetSnapshot.schemaVersion else {
            return nil
        }
        return snapshot
    }
}
