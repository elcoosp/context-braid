// `CockpitWireTests.swift` — the M93 T2 wire contract for the cockpit
// actions (`docs/milestones/M93.md`), driven through the fake daemon
// transport (REQ-020: one correlated response per request):
//
// - `tab.focus` carries `browser`/`window_id`/`tab_id` (⏎ focus; the
//   profile rides only when the tab carried one — M46 T1);
// - `repo.open` carries `repo_path`/`target` (⌘O editor);
// - `terminal.focus` addresses by tty (⌘T, M57) and decodes the honest
//   `session_targeted` report;
// - `learning.correct` carries the M70 correction shape
//   `{platform, conversation_id, action:{kind:"pin", repo}}` (⌘P, M105
//   pin parity);
// - `artifact.list` carries the INV-13 page bound and decodes the M131
//   documents the ZIP/artifacts filters read (T1).

import BraidClient
import Foundation
@testable import BraidTestSupport
import XCTest

final class CockpitWireTests: XCTestCase {
    /// The session.open handler every test handshakes through.
    private static func sessionOpenHandler() -> FakeDaemonTransport.Handler {
        { _, _ in sampleCapabilitiesJSON() }
    }

    /// Decodes the one request frame the test selects by method.
    private func requestFrame(
        _ transport: FakeDaemonTransport, method: String
    ) throws -> Envelope {
        let frames = transport.framesSent
        let frame = try XCTUnwrap(
            frames.first { candidate in
                guard let envelope = try? JSONDecoder().decode(Envelope.self, from: candidate) else {
                    return false
                }
                return envelope.method == method
            },
            "no \(method) frame was sent"
        )
        return try XCTUnwrap(try? JSONDecoder().decode(Envelope.self, from: frame))
    }

    /// ⏎ on a web session: the tab address rides `tab.focus`; the profile
    /// is omitted so the daemon's `default_profile_id` applies (M46 T1).
    func testFocusTabCarriesTheTabAddress() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "tab.focus": { _, _ in JSONValue([:]) },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
        try await client.focusTab(browser: "chrome", profileId: nil, windowId: 1, tabId: 2)

        let envelope = try requestFrame(transport, method: "tab.focus")
        let params = try XCTUnwrap(envelope.params?.objectValue)
        XCTAssertEqual(params["browser"], .string("chrome"))
        XCTAssertEqual(params["window_id"], .int(1))
        XCTAssertEqual(params["tab_id"], .int(2))
        XCTAssertNil(params["profile_id"], "the default profile is the daemon's, not ours")
        await client.close()
    }

    /// ⌘O: the validated `repo.open` shape (the daemon validates the path
    /// before spawning, M66 T3).
    func testOpenRepoCarriesPathAndTarget() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "repo.open": { _, _ in JSONValue([:]) },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
        try await client.openRepo(path: "/repos/alpha", target: .editor)

        let envelope = try requestFrame(transport, method: "repo.open")
        let params = try XCTUnwrap(envelope.params?.objectValue)
        XCTAssertEqual(params["repo_path"], .string("/repos/alpha"))
        XCTAssertEqual(params["target"], .string("editor"))
        await client.close()
    }

    /// ⌘T: the M57 address rides `terminal.focus` and the honest
    /// `session_targeted` report decodes (an app-level fallback is a
    /// distinct outcome, never a silent ok — INV-15).
    func testFocusTerminalCarriesTheAddressAndDecodesTheReport() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "terminal.focus": { _, _ in
                JSONValue([
                    "terminal_id": .string("wezterm"),
                    "driver": .string("wezterm_cli"),
                    "session_targeted": .bool(false),
                    "note": .string("raised the app window"),
                ])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
        let outcome = try await client.focusTerminal(tty: "/dev/ttys001", pid: nil, remoteHost: nil)

        let envelope = try requestFrame(transport, method: "terminal.focus")
        let params = try XCTUnwrap(envelope.params?.objectValue)
        XCTAssertEqual(params["tty"], .string("/dev/ttys001"))
        XCTAssertNil(params["pid"], "exactly one address rides the wire (REQ-022)")
        XCTAssertNil(params["remote_host"])

        XCTAssertEqual(outcome.sessionTargeted, false, "the fallback is honest (INV-15)")
        XCTAssertEqual(outcome.terminalId, "wezterm")
        XCTAssertEqual(outcome.note, "raised the app window")
        await client.close()
    }

    /// ⌘P: the M70 correction action rides the serde tag shape the
    /// daemon's `CorrectionAction` decodes (`{"kind": "pin", "repo": …}`),
    /// and the applied verdict decodes (M105 pin parity).
    func testPinSessionCarriesTheCorrectionAction() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "learning.correct": { _, _ in
                JSONValue([
                    "applied": .bool(true),
                    "learned_aliases": .int(2),
                ])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
        let applied = try await client.pinSession(
            platform: "chrome", conversationId: "https://claude.ai/chat/alpha", repo: "alpha"
        )
        XCTAssertTrue(applied)

        let envelope = try requestFrame(transport, method: "learning.correct")
        let params = try XCTUnwrap(envelope.params?.objectValue)
        XCTAssertEqual(params["platform"], .string("chrome"))
        XCTAssertEqual(params["conversation_id"], .string("https://claude.ai/chat/alpha"))
        let action = try XCTUnwrap(params["action"]?.objectValue)
        XCTAssertEqual(action["kind"], .string("pin"), "the M70 serde tag")
        XCTAssertEqual(action["repo"], .string("alpha"))
        await client.close()
    }

    /// T1: `artifact.list` rides the INV-13 page bound; the M131 documents
    /// decode into the summary the ZIP/artifacts filters read, and
    /// malformed rows stay out instead of lying (REQ-008).
    func testListArtifactsCarriesTheBoundAndDecodesDocuments() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "artifact.list": { _, _ in
                JSONValue([
                    "artifacts": .array([
                        JSONValue([
                            "id": .string("art-abc123def456-drop"),
                            "kind": .string("archive"),
                            "sha256": .string("abc123"),
                            "size": .int(1024),
                            "name": .string("agent-drop.zip"),
                            "source": JSONValue([
                                "session": .null,
                                "platform": .string("drop-inbox"),
                                "url": .null,
                            ]),
                            "location": JSONValue([
                                "repo": .string("/repos/alpha"),
                                "worktree": .null,
                            ]),
                            "created_at_ms": .int(1_766_000_000_000),
                            "state": .string("inspected"),
                            "safety_report": JSONValue([
                                "verdict": .string("clean"),
                            ]),
                            "provenance": JSONValue([
                                "origin": .string("drop_inbox"),
                                "captured_at_ms": .int(1_766_000_000_000),
                            ]),
                        ]),
                        // The malformed row: no `name`, so the honest
                        // decoder keeps it out instead of lying (REQ-008).
                        JSONValue(["id": .string("art-2")]),
                    ]),
                ])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
        let artifacts = try await client.listArtifacts(limit: 200)

        let envelope = try requestFrame(transport, method: "artifact.list")
        let params = try XCTUnwrap(envelope.params?.objectValue)
        XCTAssertEqual(params["limit"], .int(200), "the INV-13 page bound rides the request")

        XCTAssertEqual(artifacts.count, 1, "the malformed row stays out instead of lying")
        let artifact = try XCTUnwrap(artifacts.first)
        XCTAssertEqual(artifact.id, "art-abc123def456-drop")
        XCTAssertEqual(artifact.name, "agent-drop.zip")
        XCTAssertEqual(artifact.kind, "archive")
        XCTAssertEqual(artifact.repoPath, "/repos/alpha")
        XCTAssertEqual(artifact.state, "inspected")
        XCTAssertEqual(artifact.verdict, "clean")
        XCTAssertEqual(artifact.createdAtMs, 1_766_000_000_000)
        await client.close()
    }

    /// REQ-011: a coded error envelope rejects — the action surfaces
    /// through the thrown error, never as a silent success.
    func testCodedErrorRejectsTheAction() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "tab.focus": { _, _ in
                JSONValue([
                    "code": .int(3004),
                    "message": .string("unaddressable target"),
                    "title": .string("Unaddressable target"),
                    "remedy": .string("sync the tab before focusing"),
                ])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
        do {
            try await client.focusTab(browser: "chrome", profileId: nil, windowId: 1, tabId: 2)
            XCTFail("the coded error must surface")
        } catch let error as BraidClientError {
            XCTAssertEqual(error.code, 3004, "the registry code is preserved (REQ-011)")
            XCTAssertTrue(error.description.contains("unaddressable"))
        }
        await client.close()
    }
}
