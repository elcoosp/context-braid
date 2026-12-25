//! Mechanical M1 A3 split: the typed subcommand parsers shared by
//! [`crate::cli`]'s `Command` enum moved out of `cli.rs` so the top-level
//! surface stays under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). The types are unchanged;
//! `cli.rs` re-exports them.

use braid_proto::v2::AspState;
use clap::{Subcommand, ValueEnum};
use std::path::PathBuf;

/// The `braid repos add|remove` subcommands (M66 T3): pin/unpin
/// repositories in the daemon catalogue, persisted through the daemon
/// config (A1: a new user adds a root from the CLI and sees repos
/// immediately).
#[derive(Subcommand)]
pub enum ReposCommand {
    /// Pin a repository path so it is listed even outside any root.
    Add {
        /// Path of the repository to pin (`~` is expanded by the daemon).
        path: String,
    },
    /// Unpin a previously added repository path.
    Remove {
        /// The pinned repository path.
        path: String,
    },
}

/// The ASP state the reporter claims (M54 T1, `docs/asp.md` §3): the same
/// grammar the cockpit's status uses, spelled as the spec spells it.
/// The agents with a hook entry point (`braid agent hook <agent>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookAgentArg {
    /// Claude Code hook payloads (stdin JSON, M55).
    ClaudeCode,
    /// Codex CLI `notify` payloads (one JSON argument, M56).
    CodexCli,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AspStateArg {
    /// The agent is working.
    Working,
    /// The agent needs the user's attention (permission prompt, question).
    #[value(name = "needs_attention", alias = "needs-attention")]
    NeedsAttention,
    /// The agent finished its task.
    Completed,
    /// The agent is idle.
    Idle,
}

impl From<AspStateArg> for AspState {
    fn from(value: AspStateArg) -> Self {
        match value {
            AspStateArg::Working => Self::Working,
            AspStateArg::NeedsAttention => Self::NeedsAttention,
            AspStateArg::Completed => Self::Completed,
            AspStateArg::Idle => Self::Idle,
        }
    }
}

/// The `braid agent` subcommands (M54 T2): the CLI reporter the shell
/// helpers and the M55 hook mapper call.
#[derive(Subcommand)]
pub enum AgentCommand {
    /// Report one agent session's state (`asp.report`).
    Report {
        /// The state to report (`working` | `needs_attention` | `completed` | `idle`).
        #[arg(long, value_enum, value_name = "STATE")]
        state: AspStateArg,
        /// Reporter identity, e.g. `claude-code`.
        #[arg(long, value_name = "ID")]
        agent: String,
        /// Stable session id the reporter owns; repeated reports refresh
        /// the same session.
        #[arg(long, value_name = "ID")]
        session: String,
        /// Absolute repository path hint.
        #[arg(long, value_name = "PATH")]
        repo: Option<String>,
        /// Working-directory hint (resolved through the nearest git root).
        #[arg(long, value_name = "PATH")]
        cwd: Option<String>,
        /// Human title shown in the cockpit and notifications.
        #[arg(long, value_name = "TEXT")]
        title: Option<String>,
        /// Optional progress readout as `done/total`.
        #[arg(long, value_name = "DONE/TOTAL")]
        progress: Option<String>,
        /// Optional progress label shown as the tab snippet.
        #[arg(long, value_name = "TEXT")]
        label: Option<String>,
        /// Optional URL the session works on.
        #[arg(long, value_name = "URL")]
        url: Option<String>,
        /// Optional git branch the workspace has checked out (M58 T2: the
        /// companion extension publishes it).
        #[arg(long, value_name = "BRANCH")]
        branch: Option<String>,
        /// Whether the reporter's editor window is focused (M58 T2).
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        focused: Option<bool>,
    },
    /// Drive one turn of an ACP-speaking editor-embedded agent (M58 T1):
    /// spawn the agent over stdio, translate its session updates onto
    /// `asp.report`, answer permission requests with a rejection (never an
    /// auto-allow) and stop when the turn ends.
    AcPBridge {
        /// The agent id the reports carry (default `acp-agent`).
        #[arg(long, value_name = "ID")]
        agent: Option<String>,
        /// The repository hint the reports carry.
        #[arg(long, value_name = "PATH")]
        repo: Option<String>,
        /// The working-directory hint the reports carry.
        #[arg(long, value_name = "PATH")]
        cwd: Option<String>,
        /// The ACP agent command (argv) to spawn, e.g.
        /// `braid agent acp-bridge -- claude-code-acp --stdio`.
        #[arg(last = true, value_name = "COMMAND...")]
        command: Vec<String>,
    },
    /// Hook entry point installed by `braid integrate claude-code` (M55
    /// T1/T4): reads the hook payload JSON from stdin and reports it.
    /// Always exits 0 — hooks must never block the agent.
    Hook {
        /// The agent id the hook reports under (`claude-code`, `codex-cli`).
        #[arg(value_enum, value_name = "AGENT")]
        agent: Option<HookAgentArg>,
        /// The payload JSON (Codex CLI passes it as the last argv element);
        /// stdin is read when absent.
        #[arg(value_name = "PAYLOAD")]
        payload: Option<String>,
    },
}

/// The `braid integrate` subcommands (M55 T1).
#[derive(Subcommand)]
pub enum IntegrateCommand {
    /// Install, preview or remove the Claude Code hooks integration.
    ClaudeCode {
        /// What to do: install (merge hooks + backup), preview (diff of the
        /// entries install would add) or uninstall (restore the backup).
        action: IntegrateAction,
        /// Override the Claude Code settings path (defaults to
        /// `~/.claude/settings.json`).
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        settings: Option<std::path::PathBuf>,
    },
    /// Install, preview or remove the Codex CLI `notify` integration.
    CodexCli {
        /// What to do: install (set `notify` + backup), preview (the argv
        /// install would set) or uninstall (restore the backup).
        action: IntegrateAction,
        /// Override the Codex config path (defaults to
        /// `~/.codex/config.toml`).
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        config: Option<std::path::PathBuf>,
    },
    /// Install, preview or remove the opencode status plugin.
    Opencode {
        /// What to do: install (write the plugin file + backup), preview
        /// (the file install would write) or uninstall (restore/remove).
        action: IntegrateAction,
        /// Override the plugin path (defaults to
        /// `$XDG_CONFIG_HOME/opencode/plugin/context-braid.mjs`).
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        plugin: Option<std::path::PathBuf>,
    },
    /// Gemini CLI has no documented hook mechanism: print the `braid run`
    /// wrapper guidance (M56 T1 fallback).
    GeminiCli,
    /// aider has no documented hook mechanism: print the `braid run`
    /// wrapper guidance (M56 T1 fallback).
    Aider,
    /// goose has no documented hook mechanism: print the `braid run`
    /// wrapper guidance (M56 T1 fallback).
    Goose,
    /// Install, preview or remove the zsh/fish/bash prompt-hook block
    /// (M184 T1: "installed via `braid integrate shell` with
    /// backup/uninstall").
    Shell {
        /// The shell whose rc file gets the hook block.
        #[arg(value_enum)]
        shell: ShellKindArg,
        /// What to do: install (append the marker block + backup),
        /// preview (print the block) or uninstall (restore the backup).
        action: IntegrateAction,
        /// Override the rc file path (defaults to the shell's rc under
        /// `$HOME`).
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        rc: Option<std::path::PathBuf>,
    },
}

/// The `braid integrate claude-code` actions (M55 T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IntegrateAction {
    /// Merge the hook entries and back up the original settings.
    Install,
    /// Print the entries install would add.
    Preview,
    /// Remove the integration (byte-for-byte restore from the backup).
    Uninstall,
}

/// The shell kind for `braid integrate shell` (M184 T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShellKindArg {
    /// Zsh (precmd/preexec function hooks).
    Zsh,
    /// fish (event hooks).
    Fish,
    /// bash (`PROMPT_COMMAND` + DEBUG trap).
    Bash,
}

impl From<ShellKindArg> for braid_model::shell::ShellKind {
    fn from(value: ShellKindArg) -> Self {
        match value {
            ShellKindArg::Zsh => braid_model::shell::ShellKind::Zsh,
            ShellKindArg::Fish => braid_model::shell::ShellKind::Fish,
            ShellKindArg::Bash => braid_model::shell::ShellKind::Bash,
        }
    }
}

/// The prompt-hook report phase for `braid report` (M184 T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShellPhaseArg {
    /// A command just started (carries cwd/branch only — INV-08).
    Preexec,
    /// The prompt redrawn (carries duration + exit status).
    Precmd,
}

/// The scaffold language for `braid plugin new` (M203 T1: the three
/// SDKs — Rust, TypeScript, Python).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PluginLang {
    /// The Rust SDK (`crates/braid-plugin-sdk`).
    Rust,
    /// The TypeScript SDK (`docs/plugins/sdk/braid-plugin-sdk.mjs`).
    Ts,
    /// The Python SDK (`docs/plugins/sdk/braid_plugin_sdk.py`).
    Python,
}

impl std::fmt::Display for PluginLang {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self
            .to_possible_value()
            .map_or("rust".to_string(), |value| value.get_name().to_string());
        f.write_str(&name)
    }
}

/// The `braid plugin` subcommands (M203 T1): new/dev/test/pack — the
/// 30-minute plugin path (A1) with the conformance + security gate
/// (A2).
#[derive(Debug, Clone, Subcommand)]
pub enum PluginCommand {
    /// Scaffold a plugin project from the embedded templates.
    New {
        /// The plugin id (kebab-case; also the directory name).
        name: String,
        /// The parent directory (default: the current directory).
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,
        /// The SDK language to scaffold.
        #[arg(long, value_enum, default_value_t = PluginLang::Rust, value_name = "LANG")]
        lang: PluginLang,
        /// The Rust SDK crate path (the workspace checkout, e.g.
        /// `<repo>/crates/braid-plugin-sdk`); falls back to
        /// `BRAID_PLUGIN_SDK_PATH`.
        #[arg(long, value_name = "DIR")]
        sdk_path: Option<PathBuf>,
    },
    /// Drive the plugin child through the conformance gate (re-run on
    /// every source change with --watch — the hot-reload dev mode).
    Dev {
        /// The plugin directory (with its manifest.json).
        path: PathBuf,
        /// Re-run the gate on source changes.
        #[arg(long)]
        watch: bool,
        /// The maximum re-runs in --watch mode (INV-13: bounded loop).
        #[arg(long, default_value_t = 16, value_name = "N")]
        max_restarts: usize,
    },
    /// Run the conformance suite and the security lint over a plugin
    /// directory (A2).
    Test {
        /// The plugin directory (with its manifest.json).
        path: PathBuf,
    },
    /// Pack the plugin directory into a distributable `.cbplugin`
    /// archive (with CONTENTS.sha256, optionally EdDSA-signed).
    Pack {
        /// The plugin directory (with its manifest.json).
        path: PathBuf,
        /// The archive output path (default: inside the plugin dir).
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// An Ed25519 seed as 64 hex chars — signs the manifest (T3).
        #[arg(long, value_name = "HEX")]
        sign_key: Option<String>,
    },
}

/// The `braid registry` subcommands (M204 T1/T3): verify a published
/// index, plan updates against the installed packs, and fetch the static
/// index file the configured registry URL serves.
#[derive(Debug, Clone, Subcommand)]
pub enum RegistryCommand {
    /// Verify a published registry index (offline; the signature, the
    /// epoch rollback protection, the transparency chain and the
    /// kill-switch list all fail closed).
    Verify {
        /// The published index document (the exact bytes the host
        /// serves).
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        /// The trusted publisher key as 64 hex chars (the registry
        /// operator's Ed25519 verifying key).
        #[arg(long, value_name = "HEX")]
        key: String,
        /// The accepted state JSON (epoch + digest) from the last
        /// verified index; omit for a fresh client.
        #[arg(long, value_name = "FILE")]
        state: Option<PathBuf>,
        /// Emit machine-readable JSON instead of a human report.
        #[arg(long)]
        json: bool,
    },
    /// Plan updates against the installed packs (adapters auto-apply,
    /// plugins surface the permission diff until the exact version is
    /// approved).
    Plan {
        /// The published index document.
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        /// The trusted publisher key as 64 hex chars.
        #[arg(long, value_name = "HEX")]
        key: String,
        /// The installed packs JSON (a list of id/kind/version/
        /// permissions records); omit for an empty install.
        #[arg(long, value_name = "FILE")]
        installed: Option<PathBuf>,
        /// Approve a plugin version as `id@version` (repeatable).
        #[arg(long, value_name = "ID@VERSION")]
        approve: Vec<String>,
        /// Emit machine-readable JSON instead of a human plan.
        #[arg(long)]
        json: bool,
    },
    /// Fetch the static index document from the registry URL (a bare
    /// GET: no query parameters, no cookies, no per-user data — the
    /// A2 egress posture). The URL comes from the operator; nothing is
    /// fetched unless this command runs.
    Fetch {
        /// The registry index URL (from `[adapters].registry` in the
        /// config, or passed explicitly).
        #[arg(long, value_name = "URL")]
        url: String,
        /// Where to write the fetched document.
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
    },
}

/// The `braid research` subcommands (M129 T1/T2, `docs/milestones/M129.md`):
/// the usability-study instrument — score the collected SUS forms, fold
/// the task logs and machine-check the findings ledger. Every verb reads
/// local files and nothing else (A2/INV-08: no network, nothing leaves
/// the machine).
#[derive(Debug, Clone, Subcommand)]
pub enum ResearchCommand {
    /// Score the collected SUS forms (the standard Brooke arithmetic;
    /// per-participant scores, the roster mean and the plan's ≥ 80 bar).
    Sus {
        /// The responses file (JSON: `{"participants": [{"participant",
        /// "answers": [10 ints 1–5]}]}`).
        #[arg(long, value_name = "FILE")]
        responses: PathBuf,
        /// Emit machine-readable JSON instead of a human report.
        #[arg(long)]
        json: bool,
    },
    /// Fold the collected task records into completion rates and means
    /// (the plan's ≥ 90 % success bar rides the overall rate).
    Tasks {
        /// The task log (JSON: `{"tasks": [{"participant", "task",
        /// "success", "seconds", "errors"}]}`).
        #[arg(long, value_name = "FILE")]
        log: PathBuf,
        /// Emit machine-readable JSON instead of a human report.
        #[arg(long)]
        json: bool,
    },
    /// Machine-check the findings ledger (A2: "tracked and closed or
    /// scheduled" — unique ids, the S1–S4 vocabulary, known surfaces and
    /// heuristics, evidence paths that exist, owners that are milestone
    /// rows).
    Findings {
        /// The findings ledger (TOML: `[[finding]]` rows).
        #[arg(long, value_name = "FILE")]
        ledger: PathBuf,
        /// The repository root the evidence paths resolve against
        /// (default: the current directory).
        #[arg(long, value_name = "DIR", default_value = ".")]
        root: PathBuf,
        /// Emit machine-readable JSON instead of a human report.
        #[arg(long)]
        json: bool,
    },
}
