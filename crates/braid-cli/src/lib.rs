//! The `braid` command-line interface library (M19,
//! `docs/milestones/M19.md`): a first-class clap surface over the daemon's
//! protocol v2 socket plus the existing local maintenance commands.
//!
//! Split so the integration tests (`tests/cli_acceptance.rs`, M19 A1-A3),
//! the man-page generator (xtask `man-pages`) and the binary share one
//! command definition:
//!
//! - [`cli`] — the clap [`build_cli`] surface, exit codes ([`ExitCode`]) and
//!   the top-level dispatch.
//! - [`query`] — the blocking daemon client ([`query::DaemonClient`]) and
//!   the read/action commands (`status`, `repos`, `sessions`, `focus`,
//!   `open`, `mute`, `unmute`, `jump-alert`, `cycle`) with `--json` output.
//! - [`completions`] — shell completion generation and the `install
//!   --completions` step (M19 A3).
//!
//! Exit codes (M19 T2, documented for scripts): `0` success, `1` operation
//! failure (daemon unreachable, coded daemon error, I/O), `2` usage error
//! (unknown flag/subcommand — clap's own parse errors exit 2 too). Colour is
//! used only on a TTY and always honours `NO_COLOR`.

/// The ACP bridge (M58 T1, `docs/milestones/M58.md`): drives one turn of an
/// ACP-speaking editor-embedded agent and translates its session updates
/// onto `asp.report`.
pub mod acp_bridge;
/// The Claude Code integration via hooks (M55, `docs/milestones/M55.md`) —
/// shared by the binary dispatch (`braid integrate` / `braid agent hook`).
pub mod claude_hooks;
pub mod cli;
/// The M56 CLI-agent integrations (`docs/milestones/M56.md`) — Codex CLI,
/// opencode and the `braid run` wrapper.
pub mod cli_agents;
mod cli_agents_integrate;
/// The `braid auth` forge-account manager (M74 T4).
pub mod cli_args;
/// The `braid artifacts` manager (M131 T3/T4, `docs/milestones/M131.md`)
/// — shared by the binary dispatch.
pub mod cli_artifacts;
pub mod cli_auth;
pub mod cli_command;
/// The `braid commit-msg` drafter (M84 T3, `docs/milestones/M84.md`) —
/// shared by the binary dispatch.
pub mod cli_commit_msg;
/// The `braid drop` session manager (M136 T1/T3, `docs/milestones/M136.md`)
/// — shared by the binary dispatch.
pub mod cli_drop;
/// The M199 event streaming surface (`docs/milestones/M199.md`) — the
/// `braid events` reader (`--follow`, `--filter`, cursor resume) and the
/// [`cli_events::EventFeed`] seam / wire encoders the local API's
/// `/v1/events` NDJSON+SSE stream shares, with the bounded per-client
/// back-pressure (A2).
pub mod cli_events;
pub mod cli_git;
/// The `braid handoff` command (M150 T2/T3, `docs/milestones/M150.md`) —
/// the agent hand-off pack builder's CLI surface; shared by the binary
/// dispatch.
pub mod cli_handoff;
/// The `braid notes` command (M152, `docs/milestones/M152.md`) — the
/// session-notes CLI over the private run-dir store; shared by the
/// binary dispatch.
pub mod cli_notes;
/// The `braid pack` builder command (M145 T3, `docs/milestones/M145.md`)
/// — shared by the binary dispatch.
pub mod cli_pack;
/// The `braid prompts` library command (M149 T2/T3,
/// `docs/milestones/M149.md`) — shared by the binary dispatch.
pub mod cli_prompts;
/// The M209 remote-host surface (`docs/milestones/M209.md`) — the
/// `braid remote install` helper that mints the per-host `ssh -R`
/// forwarding script from the layered `[remote]` config; shared by the
/// binary dispatch.
pub mod cli_remote;
mod cli_run;
/// The M184 shell-integration arm (`docs/milestones/M184.md`) — shared
/// by the binary dispatch and the integration tests.
pub mod cli_shell;
/// The `braid snapshot` exporter command (M147 T1–T3,
/// `docs/milestones/M147.md`) — shared by the binary dispatch.
pub mod cli_snapshot;
/// The `braid standup` command (M194 T2/T3, `docs/milestones/M194.md`)
/// — the standup and changelog generator's CLI surface; shared by the
/// binary dispatch.
pub mod cli_standup;
/// The M156 `braid storage` verb (`docs/milestones/M156.md` T1/T2): the
/// usage/preview/apply/undo/export/import operator surface.
pub mod cli_storage;
pub mod completions;
/// The `braid config` manager (M14 T3) — shared by the binary dispatch.
pub mod config_cmd;
/// The installer (`braid install`/`uninstall`) — shared by the binary dispatch.
pub mod installer;
/// The M198 local API (`docs/milestones/M198.md`) — the stable REST
/// surface over HTTP-over-UDS: the route table, the OpenAPI 3.1 document
/// and the generated TypeScript/Python SDKs all render from one source
/// of truth, with M9 bearer auth and scoped capabilities.
pub mod local_api;
/// The M196 MCP server (`docs/milestones/M196.md`) — the Model Context
/// Protocol surface (`braid mcp`): the JSON-RPC 2.0 layer, the five
/// plan-named tools and resources over the [`mcp_server::McpBackend`]
/// seam, the T2 permission model (write gate, client allowlists, rate
/// limits, audit log) and both transports (stdio, HTTP-over-UDS).
pub mod mcp_server;
/// The M203 `braid plugin` surface (`docs/milestones/M203.md` T1/T3):
/// `new` scaffolds from the embedded templates, `pack` builds the
/// distributable archive (optional EdDSA manifest signature) and the
/// shared security lint backs `plugin test` (A2).
pub mod plugin_cmd;
/// The M203 conformance + dev-mode engine (`docs/milestones/M203.md`
/// T1/A2): the real-child conformance drive behind `plugin test` and
/// the bounded hot-reload dev loop.
pub mod plugin_devtest;
pub mod query;
mod query_report;
/// The M204 `braid registry` surface (`docs/milestones/M204.md`): the
/// offline fail-closed index verifier, the T2/T3 update planner and the
/// A2 bare-GET static fetch.
pub mod registry_cmd;
/// Human-facing renderers (`render_status`, `render_repos`,
/// `render_sessions`) — split out of [`query`] for the M1 A3 line budget;
/// re-exported from [`query`] for import compatibility.
pub mod render;
/// The M129 `braid research` surface (`docs/milestones/M129.md`): the
/// usability-study instrument's filesystem edges — SUS rosters, task
/// logs, findings-ledger validation — over the pure
/// `braid_model::research` model.
pub mod research_cmd;

rust_i18n::i18n!();

pub use cli::build_cli;

/// Renders a localized CLI help string (M19 T3, INV-07): the
/// `CONTEXT_BRAID_LOCALE` override wins, else English. The 7 supported
/// locales ship complete catalogs under `locales/`.
#[must_use]
pub fn localized_help(key: &str) -> String {
    let locale = std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    _rust_i18n_translate(&locale, key).to_string()
}
