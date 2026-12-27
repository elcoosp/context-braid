# ContextBraid Data Inventory (M163 T1)

> `docs/milestones/M163.md` T1: "Complete data inventory (field, purpose,
> location, retention, user control); minimize and remove anything
> unnecessary." Every row cites the code that stores the field; the
> `xtask egress-audit --inventory` gate fails CI when a citation's file
> disappears or a data-storing module is not inventoried. The zero-egress
> proof lives in `crates/braid-daemon/tests/egress.rs` (INV-08).

Scope: everything the daemon, the `braid` CLI, the native app and the
browser extension persist or transmit. Conversation **content is never
stored** — titles, snippets (capped at 256 characters) and metadata only,
and only where a row below says so.

## Collected / stored data

| Field | Purpose | Location | Retention | User control | Code |
|---|---|---|---|---|---|
| Event log rows (`kind`, `subject`, `at_ms`) | The dashboard/history feed's durable spine | `<run dir>/braid.db` `events` | `prune_events` horizon; wiped by delete-all | delete-all (`storage.wipe`) | `crates/braid-store/src/migrations.rs` |
| Notification receipts (`dedup_key`, `kind`, `at_ms`) | Exactly-once delivery accounting (INV-14) | `braid.db` `notifications` | pruned by age; wiped by delete-all | delete-all | `crates/braid-store/src/store.rs` |
| Session records (`agent_sessions`) | Session identity across restarts (M72) | `braid.db` `agent_sessions` | pruned by age; wiped by delete-all | delete-all; `session.archive` | `crates/braid-store/src/sqlite_impl.rs` |
| Agent-session documents | The M72 session document (metadata: ids, states, repo labels) | `braid.db` | same as above | delete-all | `crates/braid-store/src/sqlite_impl.rs` |
| Match corrections / learned aliases | The M70 local learning (repo↔tab binding fixes) | `braid.db` `match_corrections`, `learned_aliases` | until deleted | delete-all; `learning.*` verbs | `crates/braid-store/src/sqlite_impl.rs` |
| Artifact rows + CAS blobs | The captured artifact pipeline (M131) — ZIP/patch bytes | `braid.db` `artifacts` + `<run dir>/artifacts/cas/<sha256>` | policy (keep-N-days / quota) | delete-all; `braid artifacts` per-id delete | `crates/braid-store/src/artifacts.rs`, `crates/braid-store/src/cas.rs` |
| Apply/review/ledger rows | M140/M142/M144 provenance (ids + shas only, never contents) | `braid.db` `artifact_applies|_reviews|artifact_ledger` | ledger retention policy | delete-all | `crates/braid-store/src/sqlite_impl.rs` |
| Hand-off links | M150 session provenance edges (ids only) | `braid.db` `handoff_links` | with the sessions | delete-all | `crates/braid-store/src/store.rs` |
| Session notes / bookmarks | User-authored Markdown notes, metadata-only bookmarks (M152) | `braid.db` `session_notes`, `session_bookmarks` | until deleted | per-item verbs + delete-all | `crates/braid-store/src/notes.rs` |
| Prompt-library index | M149 index rows of the user's Markdown documents | `braid.db` `prompt_library` | until deleted | delete-all; `braid prompts` | `crates/braid-store/src/prompt_library/` |
| Agent provenance rows | M195 ledger (artifact/patch ids → commits) | `braid.db` `agent_provenance` | with the artifacts | delete-all | `crates/braid-store/src/provenance.rs` |
| Attention items | M116 inbox rows (metadata only) | `braid.db` `attention_items` | pruned by age | delete-all | `crates/braid-daemon/src/attention_inbox.rs` |
| Sync records | M207 replicated rows across the user's paired Macs | `braid.db` `sync_records` | until deleted | delete-all; unpair the device | `crates/braid-store/src/sqlite_sync.rs` |
| Structured logs (redacted titles/URLs/prompts) | M15 diagnostics | `~/Library/Logs/ContextBraid` | rotation caps | delete-all; `--debug-unsafe` opt-out | `crates/braid-daemon/src/logging/mod.rs` |
| Crash reports (redacted) | M18 diagnostics, never uploaded | `~/Library/Logs/ContextBraid/crashes` | size-capped | delete-all; explicit `braid crash share` | `crates/braid-daemon/src/crash/` |
| Chart cache (PNG sparklines) | M109 rendered charts | `<cache>/ContextBraid/charts` | content-addressed LRU | delete-all | `crates/braid-git/src/graphics.rs` |
| Metrics (in-process counters) | M17 local gauges; no exporter | memory only (`metrics.get`) | process lifetime | n/a (never persisted) | `crates/braid-daemon/src/metrics/` |
| Tab context payloads (browser → host) | Live matching (titles, ≤ 256-char snippets, M0 H-013) | daemon memory + snapshot | memory only | platform disable / delete-all | `crates/braid-proto/src/v2.rs` |
| ASP reports (agent, session id, state, optional title/repo/url) | M54 status ingestion | daemon memory (60 s TTL) | 60 s after last report | reporter's own choice | `crates/braid-proto/src/v2_asp.rs` |
| Drop config (transport, endpoint, keys) | The user-configured Drop Inbox | `~/Library/Application Support/ContextBraid/drop.json` | until edited | config file | `crates/braid-daemon/src/drop_settings.rs` |
| Forge credentials | M74 vault entries for the user's remotes | local config/Keychain-shaped store | until deleted | `braid git auth` removal | `crates/braid-git/src/vault.rs` |

## Kept by design (not "collected data")

Settings, mutes, repo bindings, project groups, sync devices and sync
toggles are the **user's own configuration** — the delete-all keeps them so
the daemon stays usable after the wipe (`crates/braid-store/src/store.rs`
`wipe_user_data` doc comment documents the split; the receipt names every
wiped category).

## Transmitted data (user-configured destinations only)

The egress proof (`crates/braid-daemon/tests/egress.rs`) runs the real
daemon flow inside an `unshare -rn` network namespace: default settings
contact nothing (A1), and the one user-configured destination in the
fixture (the self-hosted drop relay) is contacted through the production
reqwest stack exactly once. The full destination list: forge hosts from
your remotes (M73–M85), drop transports you configure (M135–M138), the
opt-in adapter-registry fetch, the updater feed, the M207 paired-host
sync. Nothing else.

## Minimization ledger

- M0 H-013: conversation snippets capped at 256 characters.
- M111/M112: notification summaries off by default
  (`[notifications.content] turn_summary`).
- M100: Spotlight donations are titles/metadata only, off by default.
- M163: delete-all keeps configuration, wipes every content category.
