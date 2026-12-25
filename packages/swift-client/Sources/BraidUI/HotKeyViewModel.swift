// `HotKeyViewModel.swift` — the live pipeline behind the shortcuts pane
// (M98, `docs/milestones/M98.md`).
//
// Drives one [`BraidSessionClient`] exactly like the other windows do
// (many front-ends, one brain): the pane reads the daemon's
// `shortcuts.describe` answer (the catalogue, the effective bindings, the
// section problems) and writes through `shortcuts.set`, the same document
// seam `config.import` persists through.
//
// A2 lives here before the wire: [`save`] evaluates the candidate through
// [`HotKeyConflicts`] — a system or duplicate conflict (or an invalid
// combo) is refused LOCALLY, the state carries the reason and nothing is
// sent. The daemon's own `E3004` gate is the second half of the same
// discipline. The read-back (INV-15): every accepted write is followed by
// a fresh describe — the pane renders what the daemon now holds, never a
// local flip.

import BraidClient
import Foundation

/// Drives one [`BraidSessionClient`] and publishes the shortcuts state.
@MainActor
public final class HotKeyViewModel: ObservableObject {
  /// The derived state the pane renders; starts honestly empty.
  @Published public private(set) var state: HotKeyState = .empty
  @Published public private(set) var connection: ConnectionState = .idle
  @Published public private(set) var lastError: String?
  /// The A2 pre-save verdict for the pane's inline warning (the recorder
  /// shows it before anything moves); `nil` = the candidate is free.
  @Published public private(set) var pendingConflict: HotKeyConflict?

  /// The bindings map the conflict evaluation reads (action → canonical
  /// text), refreshed with every describe.
  private var bindings: [String: String] = [:]
  private let client: any BraidSessionClient

  public init(client: any BraidSessionClient) {
    self.client = client
  }

  /// Opens the session and loads the describe answer. A failed read
  /// leaves the pane honestly disconnected (INV-15) — the empty state and
  /// the error, never a local guess.
  public func start(clientVersion: String, socketPath: String) async {
    connection = .connecting
    do {
      let capabilities = try await client.openSession(
        role: .app, component: "app", clientVersion: clientVersion
      )
      if let verdict = capabilities.compatibility, verdict.status != .ok {
        connection = .degraded(reason: verdict.reason)
      } else {
        connection = .live
      }
      try await refresh()
    } catch {
      connection = .failed(HotKeyViewModel.describe(error))
      lastError = HotKeyViewModel.describe(error)
    }
  }

  /// Re-reads the describe answer (the pane's refresh action and the
  /// re-open path; the daemon's layered read is fresh per call).
  public func refresh() async {
    do {
      let result = try await client.describeShortcuts()
      state = HotKeyState.derive(from: result)
      bindings = Dictionary(
        uniqueKeysWithValues: result.bindings.map { ($0.action, $0.accelerator) })
      lastError = nil
    } catch {
      lastError = HotKeyViewModel.describe(error)
    }
  }

  /// The A2 pre-save evaluation for the recorder: evaluates the candidate
  /// without sending anything (the pane shows the verdict while the user
  /// decides).
  public func evaluate(action: String, candidate: String) {
    pendingConflict = HotKeyConflicts.evaluate(
      action: action, candidate: candidate, bindings: bindings)
  }

  /// Saves one binding (or removes it with `nil`) — the A2 gate first: a
  /// conflicted or invalid candidate is refused locally, the write is
  /// never sent, and `lastError` carries the reason. An accepted write
  /// rides the daemon's seam (the daemon re-validates — a stale pane's
  /// race is the coded `E3004`) and is followed by the fresh describe
  /// read-back (INV-15).
  public func save(action: String, accelerator: String?) async {
    if let accelerator {
      if let conflict = HotKeyConflicts.evaluate(
        action: action, candidate: accelerator, bindings: bindings)
      {
        pendingConflict = conflict
        lastError = HotKeyViewModel.describe(conflict)
        return
      }
    }
    pendingConflict = nil
    do {
      _ = try await client.setShortcut(action: action, accelerator: accelerator)
      try await refresh()
    } catch {
      lastError = HotKeyViewModel.describe(error)
    }
  }

  /// The A2 verdict's user-facing sentence (the pane's inline warning).
  public static func describe(_ conflict: HotKeyConflict) -> String {
    switch conflict {
    case let .system(owner):
      return "This combination is used by \(owner) — pick another one."
    case let .duplicate(action):
      return "This combination is already bound to \(action)."
    case let .inApp(entry):
      return
        "This combination shadows the in-app \(entry) binding — the window would never see its shortcut."
    case .invalid:
      return "Use Ctrl/Alt/Shift/Cmd + a letter, digit, F1–F19 or a named key."
    }
  }

  private static func describe(_ error: Error) -> String {
    if let clientError = error as? BraidClientError {
      return String(describing: clientError)
    }
    return error.localizedDescription
  }
}
