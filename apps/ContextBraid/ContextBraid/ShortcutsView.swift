// `ShortcutsView.swift` — the settings window's Shortcuts pane (M98,
// `docs/milestones/M98.md` T2: "Recorder UI, conflict detection with
// system and common apps, per-action enable"; T3: "expose equivalent
// Raycast hotkey instructions").
//
// The pane renders the daemon's `shortcuts.describe` answer (the action
// catalogue, the effective bindings, the section problems) and edits one
// binding at a time through the view model's A2-gated save: the recorder
// captures a real key event (the local `NSEvent` monitor while recording),
// formats the canonical text through the `BraidUI.Accelerator` mirror,
// and the save is refused LOCALLY when the combo shadows a system
// shortcut or collides with another action — before anything is sent.
// Every accepted save is followed by the fresh describe read-back
// (INV-15), and each row's enable is the binding presence: an unbound
// action never registers, so "Clear" is the per-action off switch.

import AppKit
import BraidClient
import BraidUI
import SwiftUI

/// The Shortcuts pane: the daemon's catalogue, honestly editable.
struct ShortcutsPane: View {
    /// The shortcuts pipeline (describe + the A2-gated writes, M98).
    @ObservedObject var model: HotKeyViewModel
    /// The recorder state of the row currently capturing key events
    /// (exactly one at a time; `nil` = idle).
    @State private var recordingAction: String?
    /// The candidate text the recorder built (shown while deciding).
    @State private var candidate: String?

    var body: some View {
        Form {
            // The section problems banner (the describe's live-validation
            // surface — a hand-mangled `[shortcuts]` is reported, never
            // silently ignored, INV-15).
            if !model.state.problems.isEmpty {
                Section("Configuration problems") {
                    ForEach(model.state.problems, id: \.self) { problem in
                        Label(problem, systemImage: "exclamationmark.triangle")
                            .font(.footnote)
                            .foregroundStyle(.orange)
                    }
                }
            }
            if model.state.isEmpty {
                Section {
                    Text(
                        model.lastError
                            ?? "The daemon has not answered a shortcuts read yet."
                    )
                    .foregroundStyle(.secondary)
                }
            } else {
                Section("Global hotkeys") {
                    Text(
                        "Hotkeys work system-wide — also while ContextBraid is in the background. A binding shadows any app in the front, so conflicts are flagged before saving."
                    )
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    ForEach(model.state.rows) { row in
                        shortcutRow(row)
                    }
                }
            }
            // M127 T2: the in-app half of the keyboard model — the
            // per-window bindings of the shared map
            // (`design/shortcuts.json`), rendered read-only: they are
            // code-owned (the cheat sheet ⌘/ lists them in every
            // window), and the global recorder above refuses candidates
            // that would shadow them.
            ForEach(ShortcutContext.allCases.filter { $0.surface == .app }, id: \.self) {
                context in
                Section("In-app shortcuts — \(context.rawValue)") {
                    ForEach(ShortcutMap.rows(in: context)) { row in
                        VStack(alignment: .leading, spacing: 2) {
                            HStack {
                                Text(row.title)
                                    .font(.callout)
                                Spacer()
                                Text(row.glyph)
                                    .font(.system(.callout, design: .monospaced))
                                    .foregroundStyle(.secondary)
                            }
                            if let note = row.note {
                                Text(note)
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel("\(row.title), \(row.glyph)")
                    }
                }
            }
            if let conflict = model.pendingConflict {
                Section {
                    Label(HotKeyViewModel.describe(conflict), systemImage: "hand.raised")
                        .font(.footnote)
                        .foregroundStyle(.orange)
                }
            }
        }
        .formStyle(.grouped)
        // M120 T1: the pane reads as one rotor container and every control
        // inside carries its own label (the action's help text, so the
        // VoiceOver user never navigates by key codes alone).
        .accessibilityElement(children: .contain)
        .accessibilityLabel("ContextBraid keyboard shortcuts settings")
    }

    /// One action row: what it does, its binding (or the honest unbound
    /// state), the system-conflict badge on its CURRENT binding, the
    /// recorder controls and the T3 Raycast instruction.
    @ViewBuilder
    private func shortcutRow(_ row: HotKeyRow) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.help)
                        .font(.callout)
                    Text(row.labelKey)
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                        .textSelection(.enabled)
                }
                Spacer()
                if let owner = row.conflictOwner {
                    Label(owner, systemImage: "exclamationmark.triangle")
                        .font(.caption2)
                        .foregroundStyle(.orange)
                        .help("This binding shadows \(owner)")
                        .accessibilityLabel("Conflicts with \(owner)")
                }
            }
            HStack {
                if row.id == recordingAction, let candidate {
                    Text(candidate)
                        .font(.system(.body, design: .monospaced))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(.quaternary, in: RoundedRectangle(cornerRadius: 6))
                        .accessibilityLabel("Recorded combination \(candidate)")
                    Text("Press a key combination (Esc cancels)…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    // A2: the verdict gates the confirm — a conflicted
                    // candidate stays disabled until the user picks
                    // another one.
                    Button("Use") {
                        Task {
                            await model.save(action: row.id, accelerator: candidate)
                            stopRecording()
                        }
                    }
                    .disabled(model.pendingConflict != nil)
                    .accessibilityLabel("Use \(candidate) for \(row.help)")
                    Button("Cancel") { stopRecording() }
                        .accessibilityLabel("Cancel recording for \(row.help)")
                } else {
                    Text(row.binding ?? "Not bound")
                        .font(.system(.body, design: .monospaced))
                        .foregroundStyle(row.binding == nil ? .secondary : .primary)
                        .accessibilityLabel(row.binding.map { "Bound to \($0)" } ?? "Not bound")
                    Button("Record…") {
                        candidate = row.binding
                        recordingAction = row.id
                    }
                    .accessibilityLabel("Record a new shortcut for \(row.help)")
                    .accessibilityHint("Captures the next key combination you press")
                    if row.binding != nil {
                        // The per-action enable-off: clearing the binding
                        // unregisters the hotkey (defaults inherit).
                        Button("Clear") {
                            Task {
                                await model.save(action: row.id, accelerator: nil)
                            }
                        }
                        .accessibilityLabel("Clear the shortcut for \(row.help)")
                    }
                }
            }
            Text(row.raycastHint)
                .font(.caption2)
                .foregroundStyle(.secondary)
        }
        // M120 T1: the row reads as one element — the action, the binding
        // state and the Raycast instruction in one stop.
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(row.help), \(row.binding.map { "bound to \($0)" } ?? "not bound")")
        .padding(.vertical, 2)
        .background {
            // The recorder: while this row records, a local key-down
            // monitor captures real events and formats the canonical
            // text; Escape cancels. The monitor attaches only while
            // recording, so typing elsewhere is untouched.
            if row.id == recordingAction {
                KeyCaptureBackground { event in
                    handleCapturedEvent(event, for: row)
                }
            }
        }
    }

    /// Formats one captured key event into the canonical candidate text;
    /// Escape cancels, an unmappable key is reported honestly (the
    /// recorder shows nothing rather than guessing a combo, INV-15).
    private func handleCapturedEvent(_ event: NSEvent, for row: HotKeyRow) {
        guard let flags = NSEvent.ModifierFlags(acceleratorFrom: event) else {
            candidate = nil
            return
        }
        if event.keyCode == 0x35 { // kVK_Escape — cancel the recording
            stopRecording()
            return
        }
        guard let name = HotKeyService.keyName(forVirtualCode: UInt32(event.keyCode)) else {
            candidate = nil
            NSSound.beep()
            return
        }
        let accelerator = Accelerator(
            ctrl: flags.contains(.control),
            alt: flags.contains(.option),
            shift: flags.contains(.shift),
            cmd: flags.contains(.command),
            key: HotKeyKey.parse(name) ?? .char(Character(name))
        )
        candidate = accelerator.description
        // The A2 pre-save evaluation (the verdict shows while the user
        // decides — the save below re-gates).
        model.evaluate(action: row.id, candidate: accelerator.description)
    }

    private func stopRecording() {
        recordingAction = nil
        candidate = nil
    }
}

/// The recorder's capture background: attaches a local `NSEvent` monitor
/// for key downs while installed (the `record` flag's lifetime) and hands
/// them to the pane. The monitor is local — only this app's key events —
/// the GLOBAL registration is the Carbon seam the service owns, so the
/// recorded combo fires in other apps only after it is saved and applied.
private struct KeyCaptureBackground: NSViewRepresentable {
    let onEvent: (NSEvent) -> Void

    func makeNSView(context: Context) -> KeyCaptureView {
        KeyCaptureView()
    }

    func updateNSView(_ view: KeyCaptureView, context: Context) {
        view.onEvent = onEvent
        view.beginCapture()
    }

    static func dismantleNSView(_ view: KeyCaptureView, coordinator: ()) {
        view.endCapture()
    }

    /// The capture host: a transparent view owning the local monitor.
    final class KeyCaptureView: NSView {
        var onEvent: ((NSEvent) -> Void)?
        private var monitor: Any?

        func beginCapture() {
            guard monitor == nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) {
                [weak self] event in
                self?.onEvent?(event)
                return nil // consumed by the recorder
            }
        }

        func endCapture() {
            if let monitor {
                NSEvent.removeMonitor(monitor)
            }
            monitor = nil
        }

        deinit {
            endCapture()
        }
    }
}

extension NSEvent.ModifierFlags {
    /// The modifier set one captured event carries, when at least one
    /// modifier is held (a bare key is not a hotkey candidate — the
    /// grammar rejects it, so the recorder treats it as "no candidate").
    init?(acceleratorFrom event: NSEvent) {
        self.init()
        if event.modifierFlags.contains(.control) { insert(.control) }
        if event.modifierFlags.contains(.option) { insert(.option) }
        if event.modifierFlags.contains(.shift) { insert(.shift) }
        if event.modifierFlags.contains(.command) { insert(.command) }
        guard !isEmpty else { return nil }
    }
}
