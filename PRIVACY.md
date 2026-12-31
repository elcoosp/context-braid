# Privacy Policy — ContextBraid

**Last updated:** December 4, 2026

ContextBraid is a local-first developer productivity tool for macOS.

## 1. No Remote Data Collection
- ContextBraid **does not** operate external servers, analytics endpoints, or cloud telemetry.
- All communication between the browser extension, the Native Messaging host (`braid-host`), the local daemon (`braid`), and Raycast occurs strictly over a **local macOS Unix domain socket** (`~/Library/Application Support/ContextBraid/run/braid.sock`).
- Since the M0 hardening the socket and its run directory are private to your user account (directory `0700`, socket `0600`), every IPC connection is verified against your effective user id (peer-credential check), and the host shim only forwards an allow-list of message types — nothing is reachable by other local users.

## 2. Browser Permissions Explained
- **`tabs` & `host_permissions` (`z.ai`, `qwen.ai`, `gemini.google.com`, `google.com/search`, `chat.deepseek.com`):** Used solely to detect active AI coding sessions, extract repository context titles/statuses (conversation snippets capped at 256 characters, M0 H-013), and focus the matching tab when triggered from Raycast.
- **`scripting`:** Used to inject the local status detector into supported AI agent pages when the extension starts or reloads. The opt-in auto-download setting additionally enables reading the agent's own storage API inside the tab to discover generated archives (M0 H-012: never for passive status tracking).
- **`alarms` & `webRequest`:** Used locally to refresh agent status at a ≥ 30 s cadence (M0 H-050) and detect completed responses when tabs are in the background or minimized.
- **`downloads`:** Used solely to automatically save newly generated `.zip` code archives from AI agent tabs into your local `Downloads` folder. Since M0 H-014 the payload is verified as a real ZIP before any download starts (fail-closed).
- **`storage`:** Stores local deduplication keys and a local 50-entry diagnostic ring buffer (`cb_autodownload_logs`) inside `browser.storage.local`, plus a session-scoped tab snapshot in `browser.storage.session` (M0 H-050). Nothing is transmitted externally.
- **`nativeMessaging`:** Connects the browser extension to the local `ContextBraid.app` Native Messaging host on your Mac (inbound frames capped at 8 MiB, M0 H-007).

## 3. Local Diagnostic Data (M15–M18)

Everything below is stored **only on your machine**, under your private (0700) log/run directories — nothing leaves it (INV-08: zero telemetry):

- **Structured logs (M15):** rotating, size-capped log files under `~/Library/Logs/ContextBraid`; URLs, tab titles and prompts are redacted on write unless you explicitly pass `--debug-unsafe`.
- **Local metrics (M17):** in-process counters/histograms (IPC latencies, snapshot rebuild times, per-repository git-status durations, process RSS/fd gauges). The registry is closed and bounded — titles, URLs and prompts can never become metric labels — and there is **no network exporter**; the numbers leave the process only through the local `braid stats` command / `metrics.get` debug endpoint on the private socket.
- **Crash reports (M18):** when the daemon or an actor crashes, a redacted report (version, message, backtrace, last 200 log lines) is written under `~/Library/Logs/ContextBraid/crashes`. Credential-shaped material (provider tokens, URL userinfo, `token=`/`password=` assignments) is hashed before storage; sharing a report is always an explicit, user-initiated step (`braid crash share` prints a link — nothing uploads itself).
- **Safe-mode marker (M18):** a `SAFE_MODE` file next to the crash reports while the crash-loop safe mode is active; it is removed when the operator resets it.

## 3b. Agent Status Protocol Reports (M54)

CLI agents and scripts can report their state to the local daemon through the Agent Status Protocol (`docs/asp.md`). Everything below stays **on your machine**, in the daemon's memory only:

- **What a report carries:** the reporting agent's identity (e.g. `claude-code`), a session id the tool chooses, the state (`working` / `needs_attention` / `completed` / `idle`) and optional title, progress counts, repository path and URL the tool itself supplies.
- **What it never carries:** command lines, environment variables, prompts or agent output. The reporter owns what it shares; the daemon stores no more than the payload fields listed above.
- **Where it lives:** in-memory only, expires 60 s after the last report of a session, and is visible solely through the local cockpit surfaces (`braid status` / Raycast / notifications). Nothing leaves the machine (INV-08).
- **Who may report:** only processes running as your user, verified by the socket's peer-credential check; reporters are rate-limited and every payload field is size-bounded.

## 4. Data inventory and delete-all (M163)

The complete, code-cited inventory of every stored field — purpose,
location, retention and user control — lives in
[`docs/privacy/data-inventory.md`](docs/privacy/data-inventory.md) and is
drift-gated in CI (`cargo run -p xtask -- egress-audit --inventory`).

**Delete-all:** the Privacy pane's "What's stored" section (and
`braid storage --wipe --confirm`) removes every content category in one
confirmed action — sessions, events, notifications, corrections, artifacts
(+ their blobs), notes, bookmarks, hand-offs, provenance, sync records,
the log files and the chart cache — and reports the per-category receipt.
Your settings, mutes, repo bindings, project groups and paired devices are
kept so the daemon stays usable. The zero-egress proof
(`crates/braid-daemon/tests/egress.rs`) runs in CI: with default settings
the daemon contacts nothing outside your machine (INV-08), and the only
outbound destinations are the forge/drop/registry/updater hosts you
configure.

## 5. Contact
For questions or security reports, open an issue at https://github.com/elcoosp/context-braid/issues.

## Daemon-assisted artifact fetch (M48)

On browsers whose extension host ships no downloads API (Safari), the extension can ask the
local daemon to fetch an artifact URL the agent page itself offered (M48 T3, off the
`artifact.zip_fetch` protocol method):

- **Consent first:** the fetch runs only when you enabled auto-download (`auto_download_zip`,
  off by default, M108 config). With the flag off, the daemon answers `consent_disabled` and
  touches nothing.
- **Where it may go:** only `https` URLs whose host resolves under the requested platform's
  registry entry (the same `registry/platforms.yaml` hosts the extension's own match patterns
  come from; H-044 suffix semantics). A declared platform that does not match the URL's host,
  or an undeclared platform, is refused (`host_not_allowed` / `unknown_platform`). No other
  destination exists; there is no telemetry (INV-08).
- **How it lands:** through the same download-manager pipeline the Drop Inbox uses — streamed
  to a `.part` file, size-capped (512 MiB), the M134 archive-inspection gate, the macOS
  quarantine attribute, then an atomic rename into your `Downloads` folder. A redelivered
  request for the same artifact is answered `already_fetched`, never re-downloaded (INV-14).

## Browser extension permissions (M45)

The browser extension requests **no host permissions at install time**: every agent platform's
host access is optional and granted per platform, only when you enable that platform in the
extension options (INV-09 — least privilege). Granting is reversible at any time; revoking a
platform removes its host permission, unregisters its content script and stops all observation
and network listening for it. The daemon never receives tabs of disabled platforms. The local
notifications, `tabs`, `downloads`, `scripting`, `alarms`, `webRequest`, `storage` and
`nativeMessaging` permissions remain install-time required; `webRequest` listens only on the
platform origins you granted. No data leaves the machine except to the local daemon (INV-08).

## Issue-link connectors (M80)

Issue and ticket linking reads only data you already own:

- **Forge issue fetch:** when `[issue_links].enabled` is set (the gate is **off by default**), the daemon fetches the title and open/closed state of issues your branch/PR/commit text references — from the same forge host your repository's own remote already points at (e.g. `api.github.com`). No other destination, no telemetry.
- **Optional Linear/Jira connectors:** configured per user in `[issue_links.linear]` / `[issue_links.jira]` (base URL + token, both absent by default — nothing dials out). When configured, the daemon talks only to the endpoint you configured, sending only the ticket key (`ABC-123`) to resolve its title/state. Your token is stored in the local config file, never logged, and leaves the machine only toward its own endpoint.
- **What stays local:** the key parsing (branch/PR/commit text) is pure and offline; issue keys surface in the local cockpit payload only. Nothing is sent anywhere except the fetches above.

## Plugins (M202/M203)

Plugins are user-installed programs that run **out of process** on your machine and talk to the
daemon over its local stdio JSON-RPC protocol:

- **Nothing is automatic.** A plugin loads only from the manifest you install; its first run asks
  for your consent, and any change to its declared capabilities re-prompts. A global kill switch
  and a per-plugin disable stop every plugin instantly (INV-09 — least privilege).
- **Declared capabilities only.** The manifest's declared events, actions, network hosts and write
  directories are the entire gate surface: requests beyond them are refused *before the plugin
  process is ever contacted*. There are no wildcards.
- **Egress stays yours.** A plugin may contact only the exact network hosts its manifest declares —
  the same class of user-configured destination the M180 action sandbox already allows. Plugins
  introduce no new daemon destinations and no telemetry (INV-08).
- **Failures stay contained.** A crashing or hanging plugin cannot take the daemon down: every
  exchange is a bounded child process that is reaped on failure and quarantined past its failure
  budget.

## Spotlight indexing (M100)

- **Notifications (M112):** the notification **title/body default to repository names and conversation titles** (metadata). The adapter-provided turn summary (a page-derived snippet capped at 256 characters, M0 H-013) appears in a notification only when you set `[notifications.content] turn_summary = true` in the config; charts attached to notifications (`[notifications.attachments]`) are your own locally-rendered repository images — nothing in a notification leaves the machine (INV-08).

The native app can donate **titles and metadata only** (repository names,
branches, session titles, artifact file names and kinds) to the macOS
Spotlight index so repositories and artifacts are findable system-wide.
The feature is **off by default** (`privacy.spotlight_indexing` in the
daemon-owned config); the Quick Look preview extension inspects the
artifact file you open locally and sends nothing anywhere. No
conversation content, artifact bytes or blob URLs are ever donated, and
disabling the setting deletes every previously donated item from the
index. The index itself is system-local storage on your machine; no
network egress is involved (INV-08).

## AI assistant surfaces (M200)

The AI assistant surfaces — the Raycast AI tools and the Siri/Shortcuts
App Intents — read the same local daemon data the cockpit reads, over the
same local Unix socket, with no new network destination (INV-08).

- **Raycast AI tools:** the `agent-status` tool is read-only and answers
  with metadata only (repository names, branches, agent counts, honest
  states). The `focus-repo` tool drives your windows and **confirms
  before it acts**; the `build-context-pack` tool renders the bounded
  M145 context pack of one repository and **confirms before any
  repository content is shared with the AI host** — the confirmation
  names the repository and the token budget, and cancelling it means
  nothing is shared. The pack content itself is your repository's own
  text, built locally by the daemon's M145 builder; the only hop is to
  the AI host you invoked the tool from.
- **Siri/Shortcuts answers:** intent dialogs are metadata-only by
  construction (counts, branch, mute state). Session titles ride the
  assistant surfaces only while `privacy.spotlight_indexing` is on (the
  M100 gate, off by default); with the gate off the picker and Spotlight
  see the honest `session <id>` placeholder instead of a title. An
  absent gate value (an older daemon) reads as off.

## In-app feedback and diagnostics attachment (M126)

Feedback is **always user-initiated** — ContextBraid runs no survey, no
analytics and no telemetry (INV-08). The settings Feedback pane composes
a report locally and shows you the exact text before anything opens:

- **What is always in a report:** the ContextBraid version, your macOS
  version and (when the flow could answer it) the daemon version. There
  is no field that could carry repository paths, tab titles, prompts or
  conversation content — the report body is the preview you see.
- **Doctor summary (opt-in):** the one-line-per-check output of
  `braid doctor --json` (the M16 installation checks) is included only
  when you enable it for that report. The daemon already redacts the
  evidence it prints.
- **Diagnostics bundle (explicit consent):** the redacted support ZIP
  (`braid doctor --bundle` — versions, settings with secrets redacted,
  the last 200 log lines through the redactor, anonymised topology with
  hashed repository names) is written **only** after the pane shows its
  manifest preview, you pick the destination in a save panel, and the CLI
  confirms the file. Nothing uploads itself; you attach the file to the
  issue yourself.
- **The send is yours:** the submit action opens the prefilled issue in
  your browser (the GitHub issue tracker is the project's published
  contact surface); the copy action puts the same text on your clipboard.
  ContextBraid itself performs no network request for feedback.
- **Drafts stay local:** the draft and the rate-limit ledger live in the
  private (0700) `Application Support/ContextBraid/feedback` directory
  and never leave the machine.
