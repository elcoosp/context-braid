//! The M179 built-in action library (`docs/milestones/M179.md`): a
//! curated set of actions that cover most automation needs, resolved from
//! the M178 [`ActionRef`](braid_model::rules::ActionRef) the rules engine
//! emits.
//!
//! > **T1.** Actions: notify, focus session/repo/tab, open
//! > editor/terminal, mute/snooze, apply artifact (to worktree), run
//! > checks, create PR, copy to clipboard, speak, open URL, run shell
//! > command (restricted), set Focus preset, send prompt to agent
//! > (confirmation).
//! > **T3.** Reusable across CLI, UI and plugins.
//!
//! The library is the daemon-side twin of
//! [`braid_model::actions`]: it holds the [`Action`] executors behind a
//! trait object, resolves an [`ActionRef`](braid_model::rules::ActionRef)
//! by name, enforces the per-rule enablement gate (A2: restricted
//! actions cannot run without explicit user enablement per rule), and
//! checks the per-action capability requirements against an
//! [`ActionContext`]. The executors themselves are deterministic and
//! side-effect-free in this layer — they record what they *would* do as
//! an [`ActionOutcome`], so the library is testable without a macOS
//! runtime and reusable from the CLI, the UI and plugins (T3) without
//! coupling to any one surface.
//!
//! ## Safety gate (A2)
//!
//! [`SafetyClass::Restricted`](braid_model::actions::SafetyClass::Restricted)
//! actions (`run_shell`) require the rule id to appear in the engine's
//! enablement set ([`ActionLibrary::enable_for_rule`]). A restricted
//! action invoked for a rule that has not enabled it returns
//! [`ActionOutcome::Denied`] and never executes. The gate is per-rule
//! (not per-action or per-session) so a user can approve `run_shell` for
//! the one rule that needs it without opening it to every rule.

use braid_model::actions::{self, ActionSpec, SafetyClass};
use braid_model::rules::ActionRef;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// The outcome of executing one action (T1). The library is
/// side-effect-free at this layer: an executor records what it would do
/// as an [`ActionOutcome`] so the CLI/UI/plugin surfaces (T3) can render
/// it and the daemon's effects executor can perform the real I/O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionOutcome {
    /// The action ran and recorded its intended effect.
    Ran {
        /// The action name.
        name: String,
        /// The argument the rule supplied.
        arg: String,
        /// A human-readable description of the effect (for the audit log
        /// and the explain output).
        effect: String,
    },
    /// The action was denied by the safety gate (A2) or the capability
    /// check.
    Denied {
        /// The action name.
        name: String,
        /// Why (restricted-not-enabled, missing-capability, unknown).
        reason: String,
    },
    /// The action name did not resolve to a built-in (A2: never crashes).
    Unknown {
        /// The unknown action name.
        name: String,
    },
}

/// The capability context (T2: "per-action capability requirements"). The
/// surface (CLI/UI/plugin) builds one declaring which capabilities the
/// executor grants; the library checks each action's `requires` against
/// it before running.
#[derive(Debug, Clone, Default)]
pub struct ActionContext {
    /// The granted capabilities (e.g. `"clipboard"`, `"shell"`, `"forge"`).
    capabilities: BTreeSet<String>,
}

impl ActionContext {
    /// Builds an empty context (no capabilities granted).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Grants `capability`.
    #[must_use]
    pub fn with(mut self, capability: &str) -> Self {
        self.capabilities.insert(capability.to_string());
        self
    }

    /// Returns `true` when `capability` is granted.
    #[must_use]
    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.contains(capability)
    }

    /// Returns `true` when every capability in `required` is granted.
    #[must_use]
    pub fn has_all(&self, required: &[String]) -> bool {
        required.iter().all(|c| self.has(c))
    }
}

/// One action executor (T1). The library holds these behind trait objects
/// so the catalogue is open to extension (plugins, M202) without the
/// core depending on every surface.
pub trait Action: Send + Sync {
    /// The declarative spec (name, safety, params, preview, requires).
    fn spec(&self) -> ActionSpec;

    /// Executes the action for `arg` under `ctx`, returning the outcome.
    /// Never panics: a denied or unknown path returns an [`ActionOutcome`]
    /// variant (A2: invalid rules never crash the engine).
    fn execute(&self, arg: &str, ctx: &ActionContext) -> ActionOutcome;
}

/// The M179 action library (T1/T2/T3). Resolves an [`ActionRef`] by name,
/// enforces the safety + capability gates, and dispatches to the
/// matching executor.
pub struct ActionLibrary {
    executors: BTreeMap<String, Box<dyn Action>>,
    /// The per-rule enablement set (A2): rule ids that have explicitly
    /// enabled their restricted action(s).
    enabled: Mutex<BTreeSet<String>>,
}

impl ActionLibrary {
    /// Builds a library populated with the full built-in action catalogue
    /// (T1).
    #[must_use]
    pub fn builtin() -> Self {
        let mut lib = Self {
            executors: BTreeMap::new(),
            enabled: Mutex::new(BTreeSet::new()),
        };
        for spec in actions::builtin_actions() {
            lib.executors
                .insert(spec.name.clone(), Box::new(BuiltinExecutor(spec.clone())));
        }
        // M197 (docs/milestones/M197.md): the `mcp.call` action is
        // resolved by the MCP bridge executor, not the record-only
        // built-in — the disabled default (no servers, a refusing
        // transport) denies every call until the operator configures
        // `[mcp]` and installs the bridge (`mcp_bridge::install`), so
        // the unconfigured catalogue never fakes a tool run (A1/T2).
        lib.register(Box::new(crate::mcp_bridge::McpCallExecutor::disabled()));
        lib
    }

    /// Registers a custom executor (T3: reusable across plugins). A
    /// built-in name may be overridden by a plugin executor.
    pub fn register(&mut self, executor: Box<dyn Action>) {
        let name = executor.spec().name;
        self.executors.insert(name, executor);
    }

    /// Explicitly enables the restricted action(s) of `rule_id` (A2).
    pub fn enable_for_rule(&self, rule_id: &str) {
        if let Ok(mut guard) = self.enabled.lock() {
            guard.insert(rule_id.to_string());
        }
    }

    /// Returns `true` when `rule_id` has enabled its restricted action(s).
    #[must_use]
    pub fn is_enabled_for(&self, rule_id: &str) -> bool {
        self.enabled
            .lock()
            .is_ok_and(|guard| guard.contains(rule_id))
    }

    /// Resolves and executes `action_ref` for `rule_id` under `ctx` (T1).
    /// Enforces the safety gate (A2: restricted actions need per-rule
    /// enablement) and the capability gate (T2) before dispatching. Never
    /// panics: an unknown name returns [`ActionOutcome::Unknown`] (A2).
    #[must_use]
    pub fn run(&self, action_ref: &ActionRef, rule_id: &str, ctx: &ActionContext) -> ActionOutcome {
        let Some(executor) = self.executors.get(&action_ref.name) else {
            return ActionOutcome::Unknown {
                name: action_ref.name.clone(),
            };
        };
        let spec = executor.spec();
        // Capability gate (T2).
        if !ctx.has_all(&spec.requires) {
            return ActionOutcome::Denied {
                name: spec.name,
                reason: format!("missing capability (requires {:?})", spec.requires),
            };
        }
        // Safety gate (A2): restricted actions need per-rule enablement.
        if spec.safety == SafetyClass::Restricted && !self.is_enabled_for(rule_id) {
            return ActionOutcome::Denied {
                name: spec.name,
                reason: "restricted action not enabled for this rule".to_string(),
            };
        }
        executor.execute(&action_ref.arg, ctx)
    }

    /// Dry-run resolve (T3): returns the spec for `name` without
    /// executing, so the UI can render a preview and the explain output
    /// can describe what would happen.
    #[must_use]
    pub fn spec_for(&self, name: &str) -> Option<ActionSpec> {
        self.executors.get(name).map(|e| e.spec())
    }

    /// Lists every registered action spec (T3: the UI gallery).
    #[must_use]
    pub fn specs(&self) -> Vec<ActionSpec> {
        self.executors.values().map(|e| e.spec()).collect()
    }
}

/// The built-in executor: wraps an [`ActionSpec`] and produces a
/// deterministic [`ActionOutcome::Ran`] recording the intended effect.
/// The real I/O (notify, focus, clipboard, …) is performed by the
/// daemon's effects executor off this layer; the library stays
/// side-effect-free and testable (T3).
struct BuiltinExecutor(ActionSpec);

impl Action for BuiltinExecutor {
    fn spec(&self) -> ActionSpec {
        self.0.clone()
    }

    fn execute(&self, arg: &str, _ctx: &ActionContext) -> ActionOutcome {
        ActionOutcome::Ran {
            name: self.0.name.clone(),
            arg: arg.to_string(),
            effect: self.0.render_preview(arg),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_library_resolves_every_catalogue_action() {
        // T1: every named built-in action resolves to an executor.
        let lib = ActionLibrary::builtin();
        for spec in actions::builtin_actions() {
            assert!(lib.spec_for(&spec.name).is_some(), "{} resolves", spec.name);
        }
    }

    #[test]
    fn run_shell_is_denied_without_enablement() {
        // A2: "Restricted actions cannot run without explicit user
        // enablement per rule."
        let lib = ActionLibrary::builtin();
        let ctx = ActionContext::new().with("shell");
        let action = ActionRef::new("run_shell", "/usr/bin/true");
        let outcome = lib.run(&action, "rule-1", &ctx);
        assert!(
            matches!(outcome, ActionOutcome::Denied { ref reason, .. } if reason.contains("not enabled")),
            "restricted action denied without enablement: {outcome:?}"
        );
    }

    #[test]
    fn run_shell_runs_after_per_rule_enablement() {
        // A2: after explicit per-rule enablement the restricted action runs.
        let lib = ActionLibrary::builtin();
        lib.enable_for_rule("rule-1");
        let ctx = ActionContext::new().with("shell");
        let action = ActionRef::new("run_shell", "/usr/bin/true");
        let outcome = lib.run(&action, "rule-1", &ctx);
        assert!(
            matches!(outcome, ActionOutcome::Ran { .. }),
            "runs after enablement: {outcome:?}"
        );
        // enablement is per-rule, not global.
        let outcome_other = lib.run(&action, "rule-2", &ctx);
        assert!(
            matches!(outcome_other, ActionOutcome::Denied { .. }),
            "enablement is per-rule, not global"
        );
    }

    #[test]
    fn missing_capability_denies_safe_action() {
        // T2: a safe action with a capability requirement is denied when
        // the context lacks it.
        let lib = ActionLibrary::builtin();
        let ctx = ActionContext::new(); // no clipboard
        let action = ActionRef::new("copy_clipboard", "hello");
        let outcome = lib.run(&action, "rule-1", &ctx);
        assert!(
            matches!(outcome, ActionOutcome::Denied { ref reason, .. } if reason.contains("capability")),
            "missing capability denies: {outcome:?}"
        );
    }

    #[test]
    fn unknown_action_never_crashes() {
        // A2 (defence-in-depth): an unknown action name returns Unknown,
        // never panics.
        let lib = ActionLibrary::builtin();
        let ctx = ActionContext::new();
        let action = ActionRef::new("definitely_not_an_action", "x");
        let outcome = lib.run(&action, "rule-1", &ctx);
        assert!(matches!(outcome, ActionOutcome::Unknown { .. }));
    }

    #[test]
    fn safe_action_runs_without_enablement() {
        // A1: a safe action runs without any enablement.
        let lib = ActionLibrary::builtin();
        let ctx = ActionContext::new();
        let action = ActionRef::new("notify", "CI failed");
        let outcome = lib.run(&action, "rule-1", &ctx);
        assert!(matches!(outcome, ActionOutcome::Ran { .. }));
    }
}
