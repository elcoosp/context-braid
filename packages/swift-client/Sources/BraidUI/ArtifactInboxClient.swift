// ArtifactInboxClient.swift — the M139 inbox verbs on the session client
// (`docs/milestones/M139.md` T1/T2): the bounded preview, the stored-path
// read and the three file actions, spoken over protocol v2 exactly like the
// M95 verbs (`request` → decode the generated twin → honest transport
// error). The scripted `ArtifactInboxClientFake` drives the view-model
// tests (M24: deterministic, no socket).

import BraidClient
import Foundation

public protocol ArtifactInboxVerbs: Sendable {
    func artifactPreview(id: String) async throws -> ArtifactPreviewResult
    func artifactPath(id: String) async throws -> ArtifactPathResult
    func artifactOpen(id: String) async throws -> ArtifactOpenResult
    func artifactReveal(id: String) async throws -> ArtifactRevealResult
    func artifactExport(id: String) async throws -> ArtifactExportResult
}

extension BraidClient: ArtifactInboxVerbs {
    public func artifactPreview(id: String) async throws -> ArtifactPreviewResult {
        let envelope = try await request("artifact.preview", params: JSONValue(["id": .string(id)]))
        guard let result = envelope.result else {
            throw BraidClientError.transport("artifact.preview answered without a result")
        }
        return try decode(result, as: ArtifactPreviewResult.self, method: "artifact.preview")
    }

    public func artifactPath(id: String) async throws -> ArtifactPathResult {
        let envelope = try await request("artifact.path", params: JSONValue(["id": .string(id)]))
        guard let result = envelope.result else {
            throw BraidClientError.transport("artifact.path answered without a result")
        }
        return try decode(result, as: ArtifactPathResult.self, method: "artifact.path")
    }

    public func artifactOpen(id: String) async throws -> ArtifactOpenResult {
        let envelope = try await request("artifact.open", params: JSONValue(["id": .string(id)]))
        guard let result = envelope.result else {
            throw BraidClientError.transport("artifact.open answered without a result")
        }
        return try decode(result, as: ArtifactOpenResult.self, method: "artifact.open")
    }

    public func artifactReveal(id: String) async throws -> ArtifactRevealResult {
        let envelope = try await request("artifact.reveal", params: JSONValue(["id": .string(id)]))
        guard let result = envelope.result else {
            throw BraidClientError.transport("artifact.reveal answered without a result")
        }
        return try decode(result, as: ArtifactRevealResult.self, method: "artifact.reveal")
    }

    public func artifactExport(id: String) async throws -> ArtifactExportResult {
        let envelope = try await request("artifact.export", params: JSONValue(["id": .string(id)]))
        guard let result = envelope.result else {
            throw BraidClientError.transport("artifact.export answered without a result")
        }
        return try decode(result, as: ArtifactExportResult.self, method: "artifact.export")
    }
}

/// The scripted inbox client (the M95 fake pattern for this verb family):
/// staged answers recorded per verb, call history for the action pins.
public final class ArtifactInboxClientFake: ArtifactInboxVerbs, @unchecked Sendable {
    public private(set) var history: [String] = []
    public var previewAnswer: ArtifactPreviewResult?
    public var previewError: Error?
    public var pathAnswer: ArtifactPathResult?
    public var openAnswer: ArtifactOpenResult?
    public var revealAnswer: ArtifactRevealResult?
    public var exportAnswer: ArtifactExportResult?
    private let lock = NSLock()

    public init() {}

    private func record(_ verb: String) {
        lock.lock()
        history.append(verb)
        lock.unlock()
    }

    public func artifactPreview(id: String) async throws -> ArtifactPreviewResult {
        record("artifact.preview")
        if let error = previewError { throw error }
        return previewAnswer ?? ArtifactPreviewResult(
            artifact_id: id, entries: [],
            entries_truncated: false, preview_kind: "unsupported",
            text: nil, text_truncated: false, total_entries: 0
        )
    }

    public func artifactPath(id: String) async throws -> ArtifactPathResult {
        record("artifact.path")
        return pathAnswer ?? ArtifactPathResult(path: nil)
    }

    public func artifactOpen(id: String) async throws -> ArtifactOpenResult {
        record("artifact.open")
        return openAnswer ?? ArtifactOpenResult(path: "/tmp/opened")
    }

    public func artifactReveal(id: String) async throws -> ArtifactRevealResult {
        record("artifact.reveal")
        return revealAnswer ?? ArtifactRevealResult(path: "/tmp/revealed")
    }

    public func artifactExport(id: String) async throws -> ArtifactExportResult {
        record("artifact.export")
        return exportAnswer ?? ArtifactExportResult(path: "/tmp/exported")
    }
}
