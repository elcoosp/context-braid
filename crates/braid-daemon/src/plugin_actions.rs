//! The M202 actions extension point (`docs/milestones/M202.md` T2): a
//! plugin's declared actions ride the M179 action library behind the
//! same [`Action`] seam as the built-ins.
//!
//! > **T2.** Extension points: adapters (data), forge providers,
//! > terminal/editor drivers, actions, notification renderers, settings
//! > panels.
//!
//! `actions.rs` holds its executors "behind trait objects so the
//! catalogue is open to extension (plugins, M202)" — this module is
//! that extension. One [`PluginActionExecutor`] per `(plugin, action)`
//! resolves through [`PluginHost::call_action`], so the plugin host's
//! whole gate chain (kill switch, consent, quarantine, the A2
//! capability allow-list, the A1 crash isolation) applies before the
//! plugin process is ever contacted. The executor never panics: every
//! host outcome maps to an [`ActionOutcome`] (the M179 executor
//! contract).
//!
//! The action name is `plugin.<id>.<action>` — a namespace the
//! built-ins can never collide with — and the safety class is
//! [`SafetyClass::Restricted`]: third-party code is exactly the class
//! the M179/A2 per-rule enablement gate exists for.

use crate::actions::{Action, ActionContext, ActionOutcome};
use crate::plugins::{PluginDecision, PluginHost};
use braid_model::actions::{ActionSpec, ParamSpec, SafetyClass};
use std::sync::Arc;

/// The executor behind one declared plugin action (T2).
pub struct PluginActionExecutor {
    /// The plugin id (the `plugin.<id>.<action>` namespace stem).
    plugin: String,
    /// The manifest's declared action name.
    action: String,
    /// The shared host (the gate chain + transport).
    host: Arc<PluginHost>,
}

impl PluginActionExecutor {
    /// The spec for one `(plugin, action)` pair: restricted (A2 — the
    /// per-rule enablement gate applies like every third-party effect),
    /// one opaque JSON argument, no extra capability requirements (the
    /// host's own gate chain is the requirement set).
    #[must_use]
    pub fn spec_for(plugin: &str, name: &str) -> ActionSpec {
        let spec_name = format!("plugin.{plugin}.{name}");
        ActionSpec::new(
            &spec_name,
            SafetyClass::Restricted,
            "Run a plugin-provided action (M202) — gated by the plugin manifest's declared capabilities, the consent ledger and the kill switch.",
            vec![ParamSpec::new(
                "arg",
                "The JSON argument passed to the plugin action.",
            )],
            "plugin action: {arg}",
            Vec::new(),
        )
    }
}

impl Action for PluginActionExecutor {
    fn spec(&self) -> ActionSpec {
        Self::spec_for(&self.plugin, &self.action)
    }

    /// Executes one plugin action under `ctx`: every host outcome maps
    /// to an [`ActionOutcome`] — `Ran` carries the plugin's bounded
    /// reply as data, `Denied`/`Failed` degrade gracefully (the M197
    /// bridge's denial posture). Never panics.
    fn execute(&self, arg: &str, _ctx: &ActionContext) -> ActionOutcome {
        match self.host.call_action(&self.plugin, &self.action, arg) {
            PluginDecision::Ran { reply, .. } => ActionOutcome::Ran {
                name: format!("plugin.{}.{}", self.plugin, self.action),
                arg: arg.to_string(),
                effect: reply,
            },
            PluginDecision::Denied { reason, .. } => ActionOutcome::Denied {
                name: format!("plugin.{}.{}", self.plugin, self.action),
                reason: format!("plugin gate denied the action: {}", reason.as_str()),
            },
            PluginDecision::Failed { reason, .. } => ActionOutcome::Denied {
                name: format!("plugin.{}.{}", self.plugin, self.action),
                reason: format!("the plugin exchange failed: {}", reason.as_str()),
            },
        }
    }
}

/// Registers one executor per declared action of every registered
/// plugin (T2) — the daemon's and the CLI's wire-up point. The M179
/// safety gate still applies: a rule must enable the restricted action
/// per rule (`ActionLibrary::enable_for_rule`).
pub fn install(library: &mut crate::actions::ActionLibrary, host: &Arc<PluginHost>) {
    for status in host.status() {
        let manifest = host.manifest(&status.id);
        let Some(manifest) = manifest else {
            continue;
        };
        for action in &manifest.capabilities.actions {
            library.register(Box::new(PluginActionExecutor {
                plugin: manifest.id.clone(),
                action: action.clone(),
                host: Arc::clone(host),
            }));
        }
    }
}
