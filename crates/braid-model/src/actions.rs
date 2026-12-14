//! The M179 action-library model (`docs/milestones/M179.md` T2): the
//! safety classification, parameter schema and preview shape for the
//! curated set of actions the daemon's
//! [`ActionLibrary`](braid_daemon::actions::ActionLibrary) resolves.
//!
//! > **T2.** Parameter schemas, previews and per-action capability
//! > requirements.
//!
//! This module is pure domain: the [`SafetyClass`] taxonomy, the
//! [`ActionSpec`] declarative description (name, safety, parameter
//! schema, preview template, capability requirements), and the built-in
//! action catalogue ([`BUILTIN_ACTIONS`]). It must never depend on the
//! Tokio runtime or Apple frameworks (the crate boundary from
//! `docs/milestones/M1.md`). The daemon's
//! [`ActionLibrary`](braid_daemon::actions::ActionLibrary) wraps this
//! catalogue with the executors and the per-rule enablement gate (T1/T3,
//! A2).
//!
//! ## Safety classification (A1)
//!
//! Every built-in action carries a [`SafetyClass`]:
//!
//! - [`SafetyClass::Safe`] — runs with no side effect beyond the user's
//!   own workspace (notify, focus, copy to clipboard, mute/snooze, open
//!   editor/terminal/URL, speak, set Focus preset, send prompt to agent
//!   with confirmation).
//! - [`SafetyClass::Confirm`] — runs after a one-time confirmation the
//!   first time a rule uses it (apply artifact to a worktree, run
//!   checks, create PR).
//! - [`SafetyClass::Restricted`] — runs only when the user has
//!   explicitly enabled the action for the rule (run shell command).
//!   A2: "Restricted actions cannot run without explicit user
//!   enablement per rule."

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The safety classification (A1: "a safety classification
/// (safe/confirm/restricted)").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SafetyClass {
    /// Runs with no side effect beyond the user's own workspace.
    Safe,
    /// Runs after a one-time confirmation the first time a rule uses it.
    Confirm,
    /// Runs only when the user has explicitly enabled the action for the
    /// rule (A2).
    Restricted,
}

impl SafetyClass {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Confirm => "confirm",
            Self::Restricted => "restricted",
        }
    }
}

/// The parameter schema for one action (T2): the declared parameter name
/// and a human-readable description. The schema is declarative data
/// (never executed); the executor interprets the `arg` string from the
/// M178 [`ActionRef`](crate::rules::ActionRef) against it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ParamSpec {
    /// The parameter name.
    pub name: String,
    /// A human-readable description of what the parameter carries.
    pub description: String,
}

impl ParamSpec {
    /// Builds a parameter spec.
    #[must_use]
    pub fn new(name: &str, description: &str) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
        }
    }
}

/// The declarative description of one action (T2): name, safety class,
/// parameter schema, preview template and the capability requirements
/// (what the executor needs to run it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ActionSpec {
    /// The action name (matches the M178 `ActionRef::name`).
    pub name: String,
    /// The safety classification (A1).
    pub safety: SafetyClass,
    /// A one-line summary of what the action does.
    pub summary: String,
    /// The parameter schema (T2).
    pub params: Vec<ParamSpec>,
    /// The preview template (T2): a human-readable string with `{arg}`
    /// substituted from the action reference. The executor renders it
    /// for the confirmation prompt and the explain output.
    pub preview: String,
    /// The capability requirements (T2: "per-action capability
    /// requirements"). Each string names a capability the executor's
    /// context must grant (e.g. `"clipboard"`, `"shell"`, `"forge"`).
    pub requires: Vec<String>,
}

impl ActionSpec {
    /// Builds an action spec.
    #[must_use]
    pub fn new(
        name: &str,
        safety: SafetyClass,
        summary: &str,
        params: Vec<ParamSpec>,
        preview: &str,
        requires: Vec<String>,
    ) -> Self {
        Self {
            name: name.to_string(),
            safety,
            summary: summary.to_string(),
            params,
            preview: preview.to_string(),
            requires,
        }
    }

    /// Renders the preview for `arg` (T2): substitutes `{arg}`.
    #[must_use]
    pub fn render_preview(&self, arg: &str) -> String {
        self.preview.replace("{arg}", arg)
    }
}

/// The built-in action catalogue (T1): the curated set the M179 roadmap
/// names. Built fresh per call (the catalogue is small and the daemon
/// caches it via the `ActionLibrary`); a function (not a `static`) so
/// the `String`/`Vec` fields do not need a const context.
///
/// The catalogue covers: `notify`, `focus_session`, `focus_repo`,
/// `focus_tab`, `open_editor`, `open_terminal`, `mute`, `snooze`,
/// `apply_artifact`, `run_checks`, `create_pr`, `copy_clipboard`,
/// `speak`, `open_url`, `run_shell` (restricted), `mcp.call`
/// (restricted, M197), `set_focus_preset`,
/// `send_prompt`.
#[must_use]
pub fn builtin_actions() -> Vec<ActionSpec> {
    vec![
        ActionSpec::new(
            "notify",
            SafetyClass::Safe,
            "Post a local notification with the argument as the body.",
            vec![ParamSpec::new(
                "message",
                "The notification body (author template, not user content).",
            )],
            "Notify: {arg}",
            vec![],
        ),
        ActionSpec::new(
            "focus_session",
            SafetyClass::Safe,
            "Focus the window of the agent session matching the argument.",
            vec![ParamSpec::new(
                "session_id",
                "The opaque session id to focus.",
            )],
            "Focus session {arg}",
            vec!["window_system".to_string()],
        ),
        ActionSpec::new(
            "focus_repo",
            SafetyClass::Safe,
            "Focus the editor window for the repository matching the argument.",
            vec![ParamSpec::new("repo", "The repository name to focus.")],
            "Focus repo {arg}",
            vec!["window_system".to_string()],
        ),
        ActionSpec::new(
            "focus_tab",
            SafetyClass::Safe,
            "Focus the browser tab matching the argument.",
            vec![ParamSpec::new("tab_key", "The opaque tab key to focus.")],
            "Focus tab {arg}",
            vec!["window_system".to_string()],
        ),
        ActionSpec::new(
            "open_editor",
            SafetyClass::Safe,
            "Open the configured editor at the argument path.",
            vec![ParamSpec::new(
                "path",
                "The path to open (must be inside a watched repo).",
            )],
            "Open editor at {arg}",
            vec!["window_system".to_string()],
        ),
        ActionSpec::new(
            "open_terminal",
            SafetyClass::Safe,
            "Open a terminal at the argument path.",
            vec![ParamSpec::new("path", "The path to open a terminal at.")],
            "Open terminal at {arg}",
            vec!["window_system".to_string()],
        ),
        ActionSpec::new(
            "mute",
            SafetyClass::Safe,
            "Mute notifications for the argument repo until manually cleared.",
            vec![ParamSpec::new("repo", "The repository to mute.")],
            "Mute {arg}",
            vec![],
        ),
        ActionSpec::new(
            "snooze",
            SafetyClass::Safe,
            "Snooze notifications for the argument repo for a bounded window.",
            vec![ParamSpec::new("repo", "The repository to snooze.")],
            "Snooze {arg}",
            vec![],
        ),
        ActionSpec::new(
            "apply_artifact",
            SafetyClass::Confirm,
            "Apply the argument artifact id into an isolated worktree (M140).",
            vec![ParamSpec::new(
                "artifact_id",
                "The content-addressed artifact id to apply.",
            )],
            "Apply artifact {arg}",
            vec!["git".to_string(), "worktree".to_string()],
        ),
        ActionSpec::new(
            "run_checks",
            SafetyClass::Confirm,
            "Run the configured checks for the argument repo.",
            vec![ParamSpec::new("repo", "The repository to run checks in.")],
            "Run checks in {arg}",
            vec!["git".to_string()],
        ),
        ActionSpec::new(
            "create_pr",
            SafetyClass::Confirm,
            "Create a pull request for the argument branch (M143).",
            vec![ParamSpec::new("branch", "The branch to create a PR for.")],
            "Create PR for {arg}",
            vec!["forge".to_string(), "git".to_string()],
        ),
        ActionSpec::new(
            "copy_clipboard",
            SafetyClass::Safe,
            "Copy the argument text to the system clipboard.",
            vec![ParamSpec::new(
                "text",
                "The text to copy (author template).",
            )],
            "Copy to clipboard: {arg}",
            vec!["clipboard".to_string()],
        ),
        ActionSpec::new(
            "speak",
            SafetyClass::Safe,
            "Speak the argument text through the system speech synthesizer.",
            vec![ParamSpec::new(
                "text",
                "The text to speak (author template).",
            )],
            "Speak: {arg}",
            vec!["audio".to_string()],
        ),
        ActionSpec::new(
            "open_url",
            SafetyClass::Safe,
            "Open the argument URL in the default browser (must be https).",
            vec![ParamSpec::new("url", "The https URL to open.")],
            "Open URL {arg}",
            vec!["window_system".to_string()],
        ),
        ActionSpec::new(
            "run_shell",
            SafetyClass::Restricted,
            "Run a restricted shell command (allow-listed absolute path or braid subcommand).",
            vec![ParamSpec::new(
                "command",
                "The allow-listed command line (M180 sandboxes this).",
            )],
            "Run shell: {arg}",
            vec!["shell".to_string()],
        ),
        ActionSpec::new(
            "mcp.call",
            SafetyClass::Restricted,
            "Call one allow-listed tool on a user-configured MCP server (M197).",
            vec![
                ParamSpec::new("server", "The configured MCP server name ([mcp] section)."),
                ParamSpec::new(
                    "tool",
                    "The tool name — must be on the server's allow-list.",
                ),
                ParamSpec::new("arguments", "The JSON object passed to the tool."),
            ],
            "MCP call: {arg}",
            vec!["mcp".to_string()],
        ),
        ActionSpec::new(
            "set_focus_preset",
            SafetyClass::Safe,
            "Switch the macOS Focus preset named by the argument.",
            vec![ParamSpec::new("preset", "The Focus preset name.")],
            "Set Focus preset {arg}",
            vec!["window_system".to_string()],
        ),
        ActionSpec::new(
            "send_prompt",
            SafetyClass::Safe,
            "Send the argument prompt to the agent session (with confirmation).",
            vec![ParamSpec::new(
                "prompt",
                "The prompt to send (author template).",
            )],
            "Send prompt to agent: {arg}",
            vec!["window_system".to_string()],
        ),
    ]
}

/// Looks up a built-in action spec by name.
#[must_use]
pub fn builtin_action(name: &str) -> Option<ActionSpec> {
    builtin_actions().into_iter().find(|spec| spec.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_has_a_safety_class() {
        // A1: "Each action has ... a safety classification".
        for spec in builtin_actions() {
            assert!(
                matches!(
                    spec.safety,
                    SafetyClass::Safe | SafetyClass::Confirm | SafetyClass::Restricted
                ),
                "{} has a safety class",
                spec.name
            );
        }
    }

    #[test]
    fn run_shell_and_mcp_call_are_the_restricted_builtins() {
        // A2: the restricted actions are run_shell (M180 sandboxes it)
        // and mcp.call (M197: the bridge denies unlisted servers);
        // everything else is safe or confirm.
        let all = builtin_actions();
        let restricted: Vec<_> = all
            .iter()
            .filter(|s| s.safety == SafetyClass::Restricted)
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(restricted, ["run_shell", "mcp.call"]);
    }

    #[test]
    fn preview_substitutes_arg() {
        let spec = builtin_action("notify").expect("notify exists");
        assert_eq!(spec.render_preview("CI failed"), "Notify: CI failed");
    }
}
