// `SettingsView.swift` — the app's settings window (M92 T2's "Settings…"
// entry, `docs/milestones/M92.md`).
//
// The M96 settings milestone owns the full window; this scene ships the
// settings that already have real seams behind them — the "Pause
// ContextBraid" gate (M91 T4, toggled through the same honest read-back
// the menu bar uses) and the "Launch at login" registration (M91 T1,
// `BraidLaunch.LoginItemService` over `SMAppService`). Both render the
// daemon's/system's state, never a local guess (INV-15).

import BraidClient
import BraidLaunch
import BraidUI
import SwiftUI

struct SettingsView: View {
    @ObservedObject var model: MenuBarViewModel
    @State private var loginItemState: LoginItemState?
    @State private var loginItemNote: String?
    @State private var loginItemBusy = false

    var body: some View {
        Form {
            Section("Notifications") {
                Toggle(isOn: Binding(
                    get: { model.state.paused },
                    set: { _ in
                        Task { await model.togglePause() }
                    }
                )) {
                    Text("Pause ContextBraid")
                    Text("Suppresses every notification until you resume; the gate persists with the daemon config.")
                }
                .disabled(model.connection != .live)
                .accessibilityLabel(MenuBarAction.togglePause.accessibilityLabel)
                if model.connection != .live {
                    Text("Connects to the daemon to toggle the pause gate.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }

            Section("Login Item") {
                Toggle(isOn: Binding(
                    get: { loginItemState == .enabled },
                    set: { enabled in
                        Task { await setLoginItem(enabled) }
                    }
                )) {
                    Text("Launch daemon at login")
                    Text("Registers the daemon as a login item via SMAppService; the daemon stays supervised when the app quits.")
                }
                .disabled(loginItemBusy)
                if let note = loginItemNote {
                    Text(note)
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                        .accessibilityLabel("Login item state: \(note)")
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 420)
        .task { await refreshLoginItemState() }
    }

    /// Reads the system's honest registration state through the M91
    /// service; failures surface instead of guessing (INV-15).
    private func refreshLoginItemState() async {
        let service = LoginItemService()
        do {
            let state = try service.state()
            loginItemState = state
            loginItemNote = service.guidance(for: state)
        } catch {
            loginItemNote = "The login item state could not be read: \(error)"
        }
    }

    /// M91 T4: enable/disable the daemon login item through the
    /// `SMAppService` registrar, then re-read the honest state.
    private func setLoginItem(_ enabled: Bool) async {
        loginItemBusy = true
        defer { loginItemBusy = false }
        let service = LoginItemService()
        do {
            if enabled {
                try service.enable()
            } else {
                try service.disable()
            }
        } catch {
            loginItemNote = "The login item change failed: \(error)"
            return
        }
        await refreshLoginItemState()
    }
}
