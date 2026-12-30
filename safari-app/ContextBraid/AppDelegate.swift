//
//  AppDelegate.swift
//  ContextBraid
//
//  M48 T1 (`docs/milestones/M48.md`) — the containing app of the Safari
//  Web Extension. The app is the extension's distribution vehicle (T4:
//  Developer ID–signed bundle) and the App Group identity
//  (`group.com.contextbraid`, ADR 0020) the sandboxed extension shares.
//  It hosts no cockpit yet — the menu bar / cockpit / settings surfaces
//  are M92/M93/M96 on the native-app train (ADR 0020), which builds on
//  this container.
//

import AppKit

final class AppDelegate: NSObject, NSApplicationDelegate {

    func applicationDidFinishLaunching(_ notification: Notification) {
        // LSUIElement agent app: no Dock icon, no window of its own yet.
        // The daemon stays a separate supervised helper (ADR 0020 D-05) —
        // the app never owns session truth, so there is nothing to start
        // here; the extension reaches it through the shared rendezvous.
        NSApp.setActivationPolicy(.accessory)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }
}

@main
enum ContextBraidHostMain {
    static func main() {
        let app = NSApplication.shared
        let delegate = AppDelegate()
        app.delegate = delegate
        app.run()
    }
}
