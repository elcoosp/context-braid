# Threat model (M161)

> **Milestone:** [M161](../milestones/M161.md) · **Track:** `SEC` · **Scope:** T1 — "STRIDE/LINDDUN across every component and trust boundary (browser ↔ host ↔ daemon ↔ app ↔ Raycast ↔ CLI ↔ forges ↔ relay); data-flow diagrams; asset inventory."
>
> **Status of this document:** the delivery artifact the [`audit-package`](audit-prep.md) builder pins. `cargo run -p xtask -- audit-package --check` verifies every seam path cited here exists in the tree and that the STRIDE/LINDDUN/asset/trust-boundary/high-risk sections are present, so the model cannot silently drift from the code it describes. A1's two-maintainer review is the recorded human leg (see the M161 completion notes); the machine-checkable half of A1 — every high-risk threat carries a mitigation or an accepted-risk note — is the §High-risk register.

## Method

Per trust boundary we enumerate the STRIDE threats (Spoofing, Tampering, Repudiation, Information disclosure, Denial of service, Elevation of privilege) and, for the data flows that carry personal or session data, the LINDDUN privacy threats (Linkability, Identifiability, Non-repudiation, Detectability, Disclosure, Unawareness). Each threat row carries the **real seam** it would strike (file, and the enforcing test or gate where one exists) and a disposition: *mitigated* (with the enforcing seam) or *accepted-risk* (with the owning milestone and the residual). This is a living document, not a one-shot audit report: the inventory in §Asset inventory is machine-pinned, and every accepted risk names a roadmap row that can retire it.

The threat vocabulary and severity scale are the M0 ones (`S1` critical … `S4` cosmetic, `docs/milestones/M0.md`); the invariants cited are ROADMAP.md §12 (INV-01…INV-16) and are enforced by the named tests the AGENTS.md registry maps to them.

## Data flow

The system is local-first: with no Drop endpoint and no forge configured, no component opens a network socket (INV-08, enforced by the egress test `crates/braid-daemon/tests/logging_redaction.rs`).

```mermaid
flowchart LR
  subgraph Browser
    EXT[extension MV3/MV2<br/>background worker] -->|chrome.runtime.connectNative| HOST
  end
  subgraph Mac[macOS — one user session, TCC-gated]
    HOST[braid-host<br/>length-prefixed stdio] -->|UDS line-JSON v2| DAEMON
    APP[native app] <-->|UDS v2 + App Group cache| DAEMON
    RAY[Raycast] <-->|UDS v2 subscribe| DAEMON
    CLI[braid CLI / MCP / events] <-->|UDS v2| DAEMON
    PLG[plugins out-of-process] <-->|stdio JSON-RPC| DAEMON
    DAEMON -->|gix, no shell| GIT[(repos, worktrees)]
    DAEMON -->|0700 CAS + SQLite WAL| STORE[(store)]
    DAEMON -->|FFI: AX / UN / CG| OS[macOS services]
  end
  DAEMON -->|reqwest rustls + vaulted PAT| FORGE[forges GitHub GitLab …]
  DAEMON -->|drop transports| DROP[GitHub release / folder / S3]
  DROP -.->|one-time signed grants| RELAY[optional self-hosted relay]
  AGENT[coding agent sandbox] -->|POST grant| RELAY
  AGENT -->|ASP report via CLI| CLI
  EXT -->|update feed, EdDSA-signed| UPD[GitHub Releases]
```

## Asset inventory

| Asset | Where it lives | Sensitivity |
|---|---|---|
| Private run dir | `~/Library/Application Support/ContextBraid/run/`, mode `0700` (`crates/braid-daemon/src/server.rs`) | The whole IPC namespace: the UDS socket is `0600` inside it |
| Session/dashboard state | daemon memory + `braid.db` (SQLite WAL, `crates/braid-store`) | Metadata only — titles/notes opt-in; conversation content never stored (PRIVACY.md) |
| CAS blobs | `<run dir>/artifacts/cas/<sha256>` (`crates/braid-store/src/cas.rs`, service: `crates/braid-store/src/artifacts.rs`, `0700`) | Untrusted agent output until inspected (`crates/braid-store/src/inspection.rs`) |
| Forge credentials | vault (`crates/braid-git/src/vault.rs`, zeroized handles, Keychain-backed) | PATs / App tokens — never reach prompts (M136) |
| Drop session tokens | hash-only registry (`crates/braid-daemon/src/drop_auth.rs`) | Per-session, revocable; no reusable secret at rest |
| Relay grants | signed one-time tokens (`crates/braid-drop-relay/src/token.rs`) | Bounded TTL + size; consumed on first use |
| Config | `config.json` / `drop.json` (transport selection) | Endpoints and preferences; no secrets inline |
| Worktrees | managed worktrees (`crates/braid-git/src/worktrees.rs`) | Reversible by default (INV-12), protected-branch guarded |
| Logs | private dir, redacted (`docs/milestones/M15.md` conventions) | No secrets, batch-flushed |
| Update manifests | EdDSA-signed (`xtask/src/update_manifest.rs`, M22) | Release integrity |

## Trust boundaries

### B1 — Browser extension ↔ native-messaging host

Untrusted page data crosses here. The extension's background worker (`packages/extension/entrypoints/background/index.ts`) relays tab context and archives to the host (`crates/braid-host/src/lib.rs`), which frames length-prefixed messages over stdio into the daemon.

| Threat | Strike point | Disposition |
|---|---|---|
| S Tampered host manifest / spoofed host | native-messaging manifest naming `com.contextbraid.host` | Mitigated — Chromium/Firefox verify the host binary path per browser policy; the host is the signed `braid` binary itself (argv0 dispatch), not a separate script |
| T Malicious page data tampering with relayed context | `packages/extension/src/core/extractor.ts` (single-pass DOM sweep) | Mitigated — page text is data, never instructions (INV-11); the daemon renders vendor suffixes from the registry, never raw page markup |
| I Archive content exposure | auto-download pipeline | Mitigated — archives land via the M134 inspection gate before any open; content stays in the `0700` CAS |
| D DOM churn DoS | extractor | Mitigated — single-pass sweep (INV-03), batch-flushed telemetry (`storage.local` batches every 1500 ms) |
| E Privilege gain via native messaging | host → daemon v1 shim | Mitigated — the host inherits the daemon's peer-credential admission (B3); the extension's daemon role is the least-privileged one in the M9 matrix |

### B2 — Host ↔ daemon (v1 shim)

| Threat | Strike point | Disposition |
|---|---|---|
| S Rogue local process connecting to the socket | UDS in the `0700` run dir | Mitigated — `0600` socket in a `0700` directory (H-003/M9); same-UID only |
| T Frame tampering / truncation | length-prefixed framing | Mitigated — size-bounded frame parse (`fuzz_read_frame`, M25 corpus: `fuzz/fuzz_targets/`) |
| I Oversized-frame memory exhaustion | decoder | Mitigated — read caps + fuzz-pinned decode limits (INV-13) |
| DoS frame flood | accept loop | Accepted-risk — a same-UID local process can always spend its own machine's resources; the caps bound amplification (owner: M10 actor supervision, delivered) |

### B3 — All local clients ↔ daemon v2 API (app, Raycast, CLI, extension-via-host)

The daemon's UDS server (`crates/braid-daemon/src/server/connection.rs`) accepts connections and reads the peer credential; admission and per-role scopes are decided in `crates/braid-daemon/src/scopes.rs` (`decide_admission`, the M9 capability matrix: extension < plugin < cli/app/raycast).

| Threat | Strike point | Disposition |
|---|---|---|
| S UID spoofing | `SO_PEERCRED` round trip | Mitigated — kernel-delivered peer UID; admission refuses mismatches (`decide_admission`), regression-pinned in `crates/braid-daemon/tests/transport_security.rs` |
| E Scope escape (a client calling another role's methods) | scope check per method | Mitigated — every method is scope-checked against the connection's role (INV-10); the matrix is enforced by the transport-security suite |
| T State tampering via write methods | write verbs (config, repos, artifacts) | Mitigated — write verbs demand the role's `Write` capability; protected-branch operations demand explicit confirmation (M143, INV-12) |
| R Undetected state mutation | method log | Mitigated — the M82 store audit log records safe git operations; artifacts carry provenance (M131/M144) |
| I Metadata disclosure to a lesser role | subscriptions | Mitigated — role-scoped payloads; the v1 host subscription never sees `notify_deliver` payloads (M111) |
| I Metadata over the local API and event stream | `crates/braid-cli/src/local_api.rs`, `crates/braid-cli/src/cli_events.rs` | Mitigated — the M198 local API binds a UDS inside the private run dir (never TCP), the M199 event stream is scope-checked, cursor-bounded and capped per client |
| T/I Subscription tampering for the front-ends | `packages/raycast/src/lib/live.ts` | Mitigated — front-ends consume the M8 subscription feed (patch-fold with seq-gap resync, INV-04 reference stability), so no client scrapes or interpolates raw state |
| D Socket-fill DoS | per-connection buffers | Mitigated — bounded buffers, bounded streams (M199 caps: stream cap, cursor bounds) |
| E Daemon replacement by a rogue binary | launchd plist path | Accepted-risk — a same-UID attacker can rewrite the plist; the launchd agent runs from the signed, notarized install location (M21), and the doctor checks flag missing/permissive layouts (owner: M18 crash/self-recovery conventions) |

### B4 — Daemon ↔ forges

| Threat | Strike point | Disposition |
|---|---|---|
| I Credential theft from config/memory | `crates/braid-git/src/vault.rs` | Mitigated — vaulted handles zeroize on drop; the long-lived credential never enters a prompt (M136 T2: `prompt_credential` is vault-free by signature) |
| T MitM on forge traffic | `crates/braid-git/src/forge_http.rs` (reqwest + rustls) | Mitigated — TLS with certificate validation, no `danger_accept_invalid_certs`; no `gh` subprocess (M73) |
| S Forge response spoofing | parsed PR/CI payloads | Mitigated — responses are data (INV-11); rendered surfaces never execute forge content |
| E scope overshoot | token scopes | Mitigated — least-scope tokens; the M136 upload credentials are per-session and revocable |
| DoS forge rate limits | worker concurrency | Mitigated — bounded worker (`forge_worker`), per-field backoff (M88 freshness) |

### B5 — Daemon ↔ Drop transports (GitHub / folder / S3)

| Threat | Strike point | Disposition |
|---|---|---|
| T Malicious archive delivered to `~/Downloads` | `crates/braid-daemon/src/drop_ingestor.rs` | Mitigated — stream to `.part` → M134 inspection (zip-slip, symlink escape, zip-bomb ratio, encrypted entries) → atomic rename → delete-remote (INV-06); the gate fails closed before the rename |
| S Rogue endpoint substitution | `drop.json` transport selection | Mitigated — transports are user-configured and surfaced in the UI; the relay transport verifies signed grants (B6) |
| I Long-lived PAT in prompts | prompt generator | Mitigated — M136: the prompt side has no vault access by signature; session tokens are hash-only at rest |
| DoS endless polling | drop scheduler | Mitigated — three polls per completed turn on the exponential `PollWindows` schedule; zero API calls when unconfigured (M135 A2) |

### B6 — Agent sandboxes ↔ self-hosted relay

| Threat | Strike point | Disposition |
|---|---|---|
| S Grant forgery | `crates/braid-drop-relay/src/token.rs` one-time upload tokens | Mitigated — daemon-signed grants with bounded TTL (`MAX_GRANT_TTL_MS`), consumed on first use |
| I Upload eavesdropping | `crates/braid-relay/src/server.rs` HTTP/1.1 | Mitigated — loopback bind (`127.0.0.1`) by construction; deployment doc names the TLS terminator for remote exposure (accepted-risk for LAN exposure, documented in `docs/drop-relay.md`) |
| T Oversize/path-abuse uploads | request-line and body caps | Mitigated — 2 KiB request-line cap, server-wide body cap, name sanitization |
| DoS storage exhaustion | retention | Mitigated — grant TTL + relay listing caps (INV-13) |

### B7 — Daemon ↔ plugins / MCP

| Threat | Strike point | Disposition |
|---|---|---|
| E Plugin overreach | capability manifest + `crates/braid-plugin-sdk/src/lib.rs` serve loop | Mitigated — plugins are out-of-process (D-13), declare capabilities, and get the `plugin` role (below `cli/app` in the M9 matrix); the daemon side wires `crates/braid-daemon/src/plugins.rs` |
| I Tool-output injection | `crates/braid-cli/src/mcp_server.rs` / `crates/braid-daemon/src/mcp_bridge.rs` | Mitigated — MCP/tool outputs are data (INV-11); rules consume typed events, never executed text (M197) |
| T Event spoofing into the bus | event log writers | Mitigated — events are daemon-internal emissions; external reporters ride the scoped ASP surface (B3 role rules) |
| DoS runaway plugin | serve loop | Accepted-risk — crash isolation is the control (out-of-process); resource caps are the M202 follow-up the registry documents |

### B8 — Daemon ↔ OS / git / platform FFI

| Threat | Strike point | Disposition |
|---|---|---|
| E Unsafe FFI misuse | `crates/braid-platform/src/macos_impl.rs` (objc2) | Mitigated — single unsafe style behind the `Platform` trait with the deterministic fake for off-Mac tests; `unsafe_op_in_unsafe_fn = deny` workspace-wide |
| T Shell injection via repo/branch names | git operations | Mitigated — gix library calls, never a shell (M67); the safe-ops tier (`crates/braid-git/src/safe_ops.rs`, M82) scrubs env and allowlists argv; review/publish/sandbox tiers (M142/M143/M154: `crates/braid-git/src/sandbox.rs`) fail closed |
| T Worktree escape | apply pipeline (`crates/braid-git/src/worktrees.rs`, M140) | Mitigated — separate worktree only (D-11), dirty checkouts refused, protected branches demand `--confirm-protected` |
| I Notification content leakage | app + one-shot copy | Mitigated — copy rendered once daemon-side, redaction conventions from M15; concealed clipboard for tokens (H-002) |
| D Notification/AX abuse | `apps/ContextBraid/ContextBraid/NotificationDeliveryService.swift` actions | Mitigated — actions route through daemon methods (`crates/braid-daemon/src/app_group.rs` rendezvous, the `NotificationActionRouter.client` wiring in `apps/ContextBraid/ContextBraid/ContextBraidApp.swift` → `tab.focus`/`repo.mute`), not raw window control |

### B9 — Daemon ↔ app widgets (App Group)

| Threat | Strike point | Disposition |
|---|---|---|
| T Snapshot cache tampering | `group.com.contextbraid` container | Mitigated — same-UID-only container; the app publishes the cache atomically (`apps/ContextBraid/ContextBraid/WidgetSnapshotPublisher.swift`) and the widget side stays read-only; the cache is content-addressed (INV-02) |
| I Stale/mixed-state disclosure | widget timeline | Mitigated — honest-state vocabulary (INV-15); the cache is the daemon-published snapshot, never assembled client-side |

### B10 — Update / release channel

| Threat | Strike point | Disposition |
|---|---|---|
| T Malicious update | EdDSA-signed manifests (`xtask/src/update_manifest.rs`), notarized DMG (M21) | Mitigated — signature verification + channels (M22); SBOM + provenance on every release (M4) |
| I Installer bootstrap network exposure | `packages/raycast/src/bootstrap.ts` | Mitigated — checksum-verified, user-opted download path only; the default install is the signed app bundle |
| S Dependency substitution | lockfiles + `cargo deny` sources | Mitigated — `deny.toml` `[sources]`/`[bans]`, SHA-pinned CI actions (`ci-pin`), pnpm audit gate with expiry-dated allow-list (M4) |

## LINDDUN (privacy)

Session data is metadata-only: the content of conversations is never stored; titles and notes exist only when the user opts in (PRIVACY.md, INV-08's local-first promise).

| Threat | Where | Disposition |
|---|---|---|
| L Linkability of a person across sessions | stable session ids (M72) | Mitigated — ids stay on-device; the dashboard/exports carry ids only, and the ledger records ids/shas, never file contents (M144) |
| I Identifiability in artifacts/exports | exports, context packs | Mitigated — packs are scrubbed and budgeted (M145); the Drop prompt excludes `.git`; diagnostics are user-initiated and previewed (M16/M126) |
| N Non-repudiation of applied changes | provenance | Mitigated — the apply/publish/undo ledger (M140/M143/M144) attributes every operation |
| D Detectability of use (network fingerprints) | all network paths | Mitigated — zero egress by default (INV-08, egress test); forge/drop requests only to user-configured endpoints |
| U Unawareness of collected data | data inventory | Mitigated — the permissions centre catalogue (M97) + PRIVACY.md inventory; the M163 disclosure audit is the owning row for the GA polish |
| Unawareness/non-compliance of new fields | review protocol | Mitigated — §11 protocol item 7: any new collected field must update PRIVACY.md and the store justification in the same PR |

## High-risk register (A1)

Every row carries a mitigation (with its enforcing seam) or an accepted-risk note with its owner. No S1/S2 is open (the M32 bar, re-reported by the audit package).

| # | Threat | Sev | Disposition |
|---|---|---|---|
| HR-1 | Malicious archive escapes the artifact pipeline onto the filesystem | S1 | Mitigated — `crates/braid-store/src/inspection.rs` fails closed (zip-slip/absolute/symlink/device/duplicate/zip-bomb/executable/hidden/embedded/encrypted) before the atomic rename; the M154 tier model (`crates/braid-git/src/sandbox.rs`) runs review commands under the scrubbed-env tier; enforced by `crates/braid-daemon/tests/download_manager.rs` + `crates/braid-git/tests/sandbox.rs` + the `fuzz_inspect_archive` corpus |
| HR-2 | Forge credential exfiltration via a prompt or diagnostic | S1 | Mitigated — M136's structural split: `crates/braid-daemon/src/drop_auth.rs` mints per-session revocable tokens stored hash-only; `prompt_credential` has no vault path by signature; vault handles zeroize (`crates/braid-git/src/vault.rs`) |
| HR-3 | Unauthorized local client reads or writes daemon state | S1 | Mitigated — kernel peer credentials + role scopes (`crates/braid-daemon/src/scopes.rs::decide_admission`), `0600` socket in the `0700` run dir, per-method scope checks; pinned by `crates/braid-daemon/tests/transport_security.rs` (INV-10) |
| HR-4 | Supply-chain compromise (dependency or CI action) | S2 | Mitigated — M4 gates: cargo-deny/cargo-audit/pnpm-audit/gitleaks in CI, SHA-pinned actions (`ci-pin`), CycloneDX SBOMs on release; the analyzer matrix rides the nightly audit job (M161 T3) |
| HR-5 | Malicious or tampered update binary | S2 | Mitigated — EdDSA-signed manifests (M22), Developer ID + hardened runtime + notarization (M21), provenance + SBOM per release (M4) |
| HR-6 | Prompt injection from untrusted page/tool output steering the product | S2 | Mitigated as far as the product can act: untrusted content is data everywhere (INV-11) — parsed (`crates/braid-store/src/inspection.rs` inputs, response blocks), rendered, never executed; the residual social-engineering risk against the *human* is accepted and documented in the store copy (owner: M158 security review keeps it listed) |
| HR-7 | Worktree/apply writes outside the managed worktree | S2 | Mitigated — apply only into a fresh worktree (D-11), dirty checkout refusal, protected-branch guard, one-click undo + ledger (M140/M144, INV-12) |
| HR-8 | Log or bundle secret leakage | S3 | Mitigated — M15 redaction + private dirs + the egress test's redaction checks (`crates/braid-daemon/tests/logging_redaction.rs`); drop session registry is hash-only |
| HR-9 | Resource exhaustion by local actors (frames, streams, archives, event log) | S3 | Mitigated — INV-13 bounded resources everywhere (decode caps, stream caps M199, inspection caps M134, queue bounds M159), soak rig (M28) + budget gates (M27) in CI |
| HR-10 | Relay abuse on a hostile LAN | S3 | Accepted-risk — the self-hosted relay binds loopback by default and authenticates uploads with signed one-time grants (`crates/braid-relay/src/server.rs`); TLS-on-LAN is a documented deployment choice (`docs/drop-relay.md`), owner M138's follow-up notes; the optional relay is opt-in |
| HR-11 | macOS private-API probing widens attack surface | S3 | Accepted-risk — opt-in and off by default (M36), recorded against roadmap risk R12; the entitlement set stays minimal (`docs/security/entitlements.md`) |
| HR-12 | Widget/app-group cache poisoning feeding the UI wrong state | S4 | Mitigated — same-UID container, content-addressed cache (INV-02), honest-state vocabulary (INV-15) |

## Review protocol

This model is re-argued whenever a trust boundary changes: the §11 protocol requires a PR to answer "new permission? new network destination? new stored data field? new parsing of untrusted input?" and this document (and the pinned seam inventory) to move with the answer. The next external audit (M162) takes this file, the audit package (`audit-prep.md`), and the closure evidence as its starting material.
