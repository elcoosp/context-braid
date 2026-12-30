// `OnboardingView.swift` — the native onboarding flow window (M119,
// `docs/milestones/M119.md`: "A first-run experience that gets a new user
// to a working, trusted setup quickly").
//
// ADR 0020 §4: SwiftUI owns onboarding. The window renders the M119 step
// machine ([`OnboardingState`]) over the daemon's honest answers: the
// repo-roots step rides the real `repo.add` verb (M66 A1), the browsers
// step renders the `platforms.catalogue` rows with their per-family store
// links, the opt-ins step owns the app-layer opt-ins (the M91 login item
// and the M100 Spotlight donation gate), the permissions step deep-links
// the M97 center, the notification test rides `sound.preview` (M114 T2 —
// the daemon delivers the preview banner through the production notifier)
// and the summary points at `braid doctor` (M16).
//
// A2: every step is skippable and re-enterable — the step sidebar serves
// any step, the summary's rows carry a Redo action, and the Settings
// window's "Run setup again…" button opens this window (the
// [`ContextBraidApp.onboardingWindowID`] id). T2: the demo banner is
// explicit — demo mode stages the fake's answers, it never silently
// fakes a daemon (INV-15). T3: VoiceOver labels ride every control and
// every literal goes through the strings table.

import BraidClient
import BraidDesign
import BraidUI
import SwiftUI

/// The onboarding flow: the step sidebar over the current step's pane.
struct OnboardingView: View {
    @ObservedObject var model: OnboardingViewModel
    /// The step the detail pane serves; nil = the machine's current step.
    @State private var selectedStep: OnboardingStep?
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        NavigationSplitView {
            stepSidebar
        } detail: {
            Group {
                if let step = servedStep {
                    stepPane(step)
                } else {
                    completionPane
                }
            }
            .navigationTitle("Setup")
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    if model.isDemo {
                        Label("Sample data", systemImage: "sparkles")
                            .labelStyle(.titleAndIcon)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .accessibilityLabel("Demo mode: the flow runs on staged sample data")
                    }
                }
            }
        }
        .frame(minWidth: 640, minHeight: 440)
        .task {
            guard model.connection == .idle else { return }
            await model.start(
                clientVersion: ContextBraidApp.clientVersion,
                socketPath: BraidClient.defaultSocketPath()
            )
        }
    }

    /// The step the detail pane renders: the explicit selection (A2's
    /// re-entry — any step is reachable), defaulting to the machine's
    /// current step.
    private var servedStep: OnboardingStep? {
        selectedStep ?? model.currentStep
    }

    /// The sidebar: one row per step with its honest state badge — the
    /// same checklist the summary pane renders.
    private var stepSidebar: some View {
        List(selection: Binding(
            get: { servedStep },
            set: { selectedStep = $0 }
        )) {
            ForEach(OnboardingStep.allCases) { step in
                HStack {
                    stepStateSymbol(step)
                    Text(Self.stepTitle(step))
                    Spacer()
                }
                .tag(step)
                .accessibilityLabel("\(Self.stepTitle(step)), \(Self.stateDescription(step, model: model))")
            }
        }
        .listStyle(.sidebar)
        .accessibilityLabel("Setup steps")
    }

    /// The sidebar's state symbol (INV-15: the record is the truth).
    @ViewBuilder
    private func stepStateSymbol(_ step: OnboardingStep) -> some View {
        switch model.state.record(for: step)?.state {
        case .completed:
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
        case .skipped:
            Image(systemName: "arrow.uturn.right.circle").foregroundStyle(.secondary)
        default:
            Image(systemName: "circle").foregroundStyle(.secondary)
        }
    }

    // MARK: - Step panes

    /// One step's pane: the content, the primary action and the footer
    /// with the always-available Skip (A2).
    @ViewBuilder
    private func stepPane(_ step: OnboardingStep) -> some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if model.isResumed {
                        Label(
                            "Setup resumed where you left off — every step stays re-enterable.",
                            systemImage: "clock.arrow.circlepath"
                        )
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .accessibilityLabel("Setup resumed from your saved progress")
                    }
                    switch step {
                    case .welcome: welcomePane
                    case .privacy: privacyPane
                    case .repoRoots: repoRootsPane
                    case .browsers: browsersPane
                    case .platformOptIns: optInsPane
                    case .permissions: permissionsPane
                    case .notificationTest: notificationTestPane
                    case .cliAgents: cliAgentsPane
                    case .summary: summaryPane
                    }
                }
                .padding(20)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            Divider()
            stepFooter(step)
        }
    }

    /// The step footer: the primary Continue plus the always-available
    /// Skip (A2 — no step is a hard gate).
    private func stepFooter(_ step: OnboardingStep) -> some View {
        HStack {
            Button("Skip this step") {
                model.skip(step)
                selectedStep = nil
            }
            .accessibilityLabel("Skip \(Self.stepTitle(step)) and move on")
            Spacer()
            Button("Continue") {
                model.complete(step)
                selectedStep = nil
            }
            .keyboardShortcut(.defaultAction)
            .accessibilityLabel("Continue past \(Self.stepTitle(step))")
        }
        .padding(12)
    }

    /// T1: the welcome step — what the product is, and the privacy
    /// promise up front (the plan: "welcome + privacy promise").
    private var welcomePane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Welcome to ContextBraid")
                .font(.largeTitle.bold())
            Text(
                "Mission control for AI-assisted development: every agent working on every repository, one calm place, with your output reviewed and reversible."
            )
            .font(.body)
            Text("Local-first, zero telemetry. Your work never leaves this Mac unless you connect a forge yourself.")
                .font(.callout)
                .foregroundStyle(.secondary)
        }
    }

    /// T1: the privacy step — the data inventory in one glance, with the
    /// full document one click away (the PRIVACY.md URL the store listing
    /// already serves).
    private var privacyPane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("What ContextBraid collects")
                .font(.title2.bold())
            VStack(alignment: .leading, spacing: 6) {
                Label("Repository names and session titles — stored locally only.", systemImage: "internaldrive")
                Label("No accounts, no analytics, no cloud relays by default.", systemImage: "shield.lefthalf.filled")
                Label("Network use only where you configure it (forges, Drop endpoints).", systemImage: "network")
            }
            .font(.callout)
            Button("Read the privacy document") {
                if let url = URL(
                    string: "https://github.com/elcoosp/context-braid/blob/main/PRIVACY.md"
                ) {
                    NSWorkspace.shared.open(url)
                }
            }
            .accessibilityLabel("Open the privacy document in your browser")
        }
    }

    /// T1: the repo-roots step — add a root through the real `repo.add`
    /// verb and watch the catalogue answer (M66 A1).
    private var repoRootsPane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Point ContextBraid at your repositories")
                .font(.title2.bold())
            Text("Add a folder that contains Git repositories; the daemon discovers the repos inside it.")
                .font(.callout)
                .foregroundStyle(.secondary)
            if !model.repoRoots.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(model.repoRoots, id: \.self) { root in
                        Label(root, systemImage: "folder")
                            .font(.system(.callout, design: .monospaced))
                            .textSelection(.enabled)
                    }
                }
            }
            RepoRootAddField(model: model)
            if let error = model.lastError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.coral)
                    .accessibilityLabel("The root was rejected: \(error)")
            }
        }
        .task {
            // The discovery catalogue the step previews (the M66 rows).
            await model.loadRepos()
        }
    }

    /// T1: the browsers step — per detected browser, the ready state or
    /// the store link (the M35 registry rows with their probe answer).
    private var browsersPane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Connect your browsers")
                .font(.title2.bold())
            Text("The extension reports AI agent tabs to the daemon. Install it per browser below.")
                .font(.callout)
                .foregroundStyle(.secondary)
            if model.browserRows.isEmpty {
                Text("The daemon has not answered a browser catalogue yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            ForEach(model.browserRows, id: \.id) { browser in
                HStack {
                    Image(systemName: browser.installed ? "checkmark.circle.fill" : "globe")
                        .foregroundStyle(browser.installed ? Color.green : Color.secondary)
                    Text(browser.label)
                    Spacer()
                    if browser.id == "safari" {
                        Text("Ships with the app — enable it in Safari's extension settings.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else if browser.installed {
                        Text("Ready for the extension")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else if let link = OnboardingInstallLinks.extensionInstallLink(forBrowserId: browser.id) {
                        Button("Install extension") {
                            NSWorkspace.shared.open(link)
                        }
                        .accessibilityLabel("Open the extension store for \(browser.label)")
                    }
                }
            }
        }
    }

    /// T1: the platform opt-ins step — the app-layer opt-ins the app owns
    /// (the M91 login item, the M100 Spotlight donation gate); both off
    /// by default, both re-enterable from Settings.
    private var optInsPane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Optional platform features")
                .font(.title2.bold())
            Text("Both stay off unless you turn them on, and both remain editable in Settings.")
                .font(.callout)
                .foregroundStyle(.secondary)
            Toggle(isOn: Binding(
                get: { spotlightOptIn },
                set: { enabled in
                    Task { await model.setSpotlightIndexing(enabled) }
                }
            )) {
                Text("Index session titles for Spotlight search")
                Text("Donates session titles and metadata to the system Spotlight index; the daemon-owned gate stays honest in Settings.")
            }
            .accessibilityLabel("Spotlight indexing opt-in")
            Text("The daemon login item is managed in Settings → General.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    /// T1: the permissions step — the M97 center is the one place that
    /// explains, requests and verifies; the flow deep-links it and never
    /// prompts itself (the M97 just-in-time policy).
    private var permissionsPane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Permissions")
                .font(.title2.bold())
            let attention = model.permissions.attentionRows.count
            if model.permissions.rows.isEmpty {
                Text("The probe has not answered yet — open the permissions center for the live state.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else if attention == 0 {
                Text("Everything the cockpit needs is granted.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                Text("Some permissions need attention — open the center for which ones.")
                    .font(.callout)
            }
            Button("Open the Permissions Center") {
                openWindow(id: ContextBraidApp.permissionsWindowID)
            }
            .accessibilityLabel("Open the permissions center window")
        }
    }

    /// T1: the notification-test step — one real preview banner through
    /// the production notifier (M114 T2), so the user hears exactly what
    /// an alert will sound like.
    private var notificationTestPane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("See a notification")
                .font(.title2.bold())
            Text("Send one test alert now — it rides the exact delivery path your real alerts use.")
                .font(.callout)
                .foregroundStyle(.secondary)
            Button("Send a test notification") {
                Task { await model.testNotification() }
            }
            .accessibilityLabel("Send a test notification through the real delivery path")
            if let error = model.lastError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.coral)
            }
        }
    }

    /// T1: the CLI-agent step — the M55/M56 integrations, pointed at the
    /// real `braid integrate` command.
    private var cliAgentsPane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("CLI coding agents")
                .font(.title2.bold())
            Text("ContextBraid can also watch terminal agents. Integrate one from your terminal:")
                .font(.callout)
                .foregroundStyle(.secondary)
            if model.cliAgents.isEmpty {
                Text("The daemon has not answered an agent catalogue yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            ForEach(model.cliAgents, id: \.id) { agent in
                HStack {
                    Text(agent.label)
                    Spacer()
                    Text("braid integrate \(agent.id)")
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    /// T1: the summary — the checklist, the redo actions (A2) and the
    /// `braid doctor` pointer (M16) for the final trust check.
    private var summaryPane: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("You are set up")
                .font(.title2.bold())
            ForEach(OnboardingStep.allCases) { step in
                HStack {
                    stepStateSymbol(step)
                    Text(Self.stepTitle(step))
                    Spacer()
                    if model.state.record(for: step) != nil {
                        Button("Redo") {
                            model.reenter(step)
                            selectedStep = step
                        }
                        .controlSize(.small)
                        .accessibilityLabel("Redo \(Self.stepTitle(step))")
                    }
                }
            }
            Divider()
            Text("For a full health check of the installation, run:")
                .font(.callout)
            Text("braid doctor")
                .font(.system(.body, design: .monospaced))
                .textSelection(.enabled)
        }
    }

    /// The post-completion pane: every step settled — the flow's honest
    /// end state.
    private var completionPane: some View {
        VStack(spacing: 12) {
            Image(systemName: "checkmark.seal.fill")
                .font(.system(size: 40))
                .foregroundStyle(.green)
            Text("Setup is complete")
                .font(.title2.bold())
            Text("Every step is re-enterable from Settings → General → Run setup again.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
        }
        .padding()
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Setup is complete")
    }

    // MARK: - Helpers

    /// The Spotlight opt-in's honest read: the daemon's config answer is
    /// the gate (M100); an absent answer means still off — never a guess.
    private var spotlightOptIn: Bool {
        model.spotlightIndexing ?? false
    }

    /// The sidebar's step titles (the strings table carries them).
    static func stepTitle(_ step: OnboardingStep) -> String {
        switch step {
        case .welcome: String(localized: "Welcome")
        case .privacy: String(localized: "Privacy")
        case .repoRoots: String(localized: "Repositories")
        case .browsers: String(localized: "Browsers")
        case .platformOptIns: String(localized: "Opt-ins")
        case .permissions: String(localized: "Permissions")
        case .notificationTest: String(localized: "Test notification")
        case .cliAgents: String(localized: "CLI agents")
        case .summary: String(localized: "Summary")
        }
    }

    /// The sidebar row's state description (VoiceOver).
    private static func stateDescription(_ step: OnboardingStep, model: OnboardingViewModel) -> String {
        switch model.state.record(for: step)?.state {
        case .completed: String(localized: "completed")
        case .skipped: String(localized: "skipped")
        default: String(localized: "pending")
        }
    }
}

/// The repo-root field (M66 A1): the path field plus the Add button; a
/// rejection surfaces the daemon's coded error through the model.
struct RepoRootAddField: View {
    @ObservedObject var model: OnboardingViewModel
    @State private var path: String = ""

    var body: some View {
        HStack {
            TextField("/path/to/your/projects", text: $path)
                .textFieldStyle(.roundedBorder)
                .accessibilityLabel("Repository root folder path")
            Button("Add root") {
                let candidate = path
                path = ""
                Task { await model.addRepoRoot(path: candidate) }
            }
            .disabled(path.trimmingCharacters(in: .whitespaces).isEmpty)
            .accessibilityLabel("Add the repository root")
        }
    }
}

/// The first-run gate (T1: the flow opens itself on a fresh install): the
/// cockpit window's wrapper opens the onboarding window once, when no
/// persisted progress exists — a completed or in-progress setup never
/// re-triggers (the Settings re-entry owns it from there).
struct FirstRunGate<Content: View>: View {
    @ObservedObject var model: OnboardingViewModel
    @ViewBuilder let content: () -> Content
    @Environment(\.openWindow) private var openWindow
    @State private var checked = false

    var body: some View {
        content()
            .task {
                guard !checked else { return }
                checked = true
                if !model.isDemo && model.isFirstRun {
                    openWindow(id: ContextBraidApp.onboardingWindowID)
                }
            }
    }
}
