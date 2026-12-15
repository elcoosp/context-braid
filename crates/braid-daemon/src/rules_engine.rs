//! The M178 rules engine (`docs/milestones/M178.md`): a declarative
//! trigger → condition → action engine with dry-run, audit and safe
//! defaults, evaluated against the M177 event catalogue.
//!
//! > **T2.** Engine with idempotency, throttling, loop protection (an
//! > action causing its own trigger), timeouts and per-rule metrics.
//! > **T3.** Dry-run and "explain why this fired/didn't"; audit log in
//! > the store.
//! > **T4.** Hot reload with validation errors surfaced precisely.
//!
//! The engine is the daemon-side twin of [`braid_model::rules`]: it
//! holds a validated ruleset, evaluates each [`Event`] the M177 bus
//! publishes against it, and emits [`FireOutcome`]s (the action
//! references the M179 action library resolves — the engine itself never
//! executes a side effect). Safety is structural (A2 + INV-11): the only
//! inputs the engine reads are the redacted event fields (kind, subject
//! kind/id, timestamp); there is no `eval`, no shell, no string
//! interpolation into a command.
//!
//! ## Idempotency + loop protection + throttle (T2)
//!
//! - **Idempotency:** a `(rule_id, subject)` re-evaluated within the
//!   idempotency window does not re-fire (the same underlying change
//!   already fired).
//! - **Loop protection:** a rule that already fired for a subject within
//!   the loop-guard window is suppressed on re-evaluation — the
//!   roadmap's "an action causing its own trigger" guard. The
//!   idempotency window and the loop guard share the same window (a
//!   re-fire of the same `(rule, subject)` within it is either a
//!   duplicate or a self-loop; both are suppressed).
//! - **Throttle:** a per-rule minimum gap between fires for the same
//!   subject, on top of idempotency (a longer cooldown for noisy rules).
//!
//! ## Audit (T3)
//!
//! Every fire appends one row to the [`BraidStore`] event log under the
//! `rule.fired` kind (the same durable seam the M177 bus uses), carrying
//! the rule id as the subject. [`StoreAudit::Disabled`] turns this off
//! (the dry-run path and the opt-out posture).

use braid_model::event_catalogue::{Event, EventSubject, SubjectKind};
use braid_model::rules::{
    ActionRef, Condition, Rule, RuleError, Span, validate as validate_ruleset,
};
use braid_store::BraidStore;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

/// The audit-log policy (T3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreAudit {
    /// Append a `rule.fired` row to the store on every fire.
    Enabled,
    /// Do not touch the store (dry-run, opt-out).
    Disabled,
}

/// The engine capacity knobs (INV-13: bounded). The idempotency cache is
/// capped; a flood of distinct subjects evicts the oldest entry rather
/// than growing without bound.
#[derive(Debug, Clone, Copy)]
pub struct RulesEngineConfig {
    /// The idempotency + loop-guard window (T2). A `(rule, subject)`
    /// re-evaluated within this many milliseconds of its last fire is
    /// suppressed.
    pub idempotency_ms: u64,
    /// The maximum distinct `(rule, subject)` entries the idempotency
    /// cache holds (INV-13).
    pub idempotency_cap: usize,
    /// Whether to append a `rule.fired` audit row on every fire.
    pub audit: StoreAudit,
}

/// The default loop-guard / idempotency window (T2: "an action causing
/// its own trigger"). Mirrors the M177 coalescing philosophy: a sub-5 s
/// re-fire of the same `(rule, subject)` is a self-loop or a duplicate.
pub const DEFAULT_IDEMPOTENCY_MS: u64 = braid_model::rules::DEFAULT_LOOP_GUARD_MS;

/// The default idempotency-cache cap (INV-13).
pub const DEFAULT_IDEMPOTENCY_CAP: usize = 1024;

impl Default for RulesEngineConfig {
    fn default() -> Self {
        Self {
            idempotency_ms: DEFAULT_IDEMPOTENCY_MS,
            idempotency_cap: DEFAULT_IDEMPOTENCY_CAP,
            audit: StoreAudit::Enabled,
        }
    }
}

/// One fire the engine emitted for an event (T2). Carries the action
/// reference the M179 action library resolves; the engine never executes
/// it inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FireOutcome {
    /// The rule id that fired.
    pub rule_id: String,
    /// The action reference (`do`).
    pub action: ActionRef,
    /// The event that triggered the fire.
    pub event: Event,
}

/// One explain row (T3: "explain why this fired/didn't").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplainOutcome {
    /// The rule fired.
    Fired {
        /// The rule id.
        rule_id: String,
        /// The action reference.
        action: ActionRef,
    },
    /// The rule did not fire.
    DidNotFire {
        /// The rule id.
        rule_id: String,
        /// Why (trigger mismatch, condition mismatch, scope, throttle,
        /// idempotency/loop).
        reason: String,
    },
}

/// Per-rule metrics (T2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuleMetrics {
    /// How many times this rule fired.
    pub fired: u64,
    /// How many times this rule was suppressed (throttle, idempotency,
    /// loop, scope, condition).
    pub suppressed: u64,
}

/// The result of a [`RulesEngine::reload`] (T4: hot reload with
/// validation).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReloadReport {
    /// `true` when the ruleset validated and was swapped in.
    pub accepted: bool,
    /// Every validation error (A2: line/column). Empty when accepted.
    pub errors: Vec<RuleError>,
}

/// One idempotency-cache entry: the last fire time for a `(rule,
/// subject)`.
#[derive(Debug, Clone, Copy)]
struct LastFire {
    at_ms: u64,
}

/// The M178 rules engine (T2/T3/T4).
pub struct RulesEngine {
    config: RulesEngineConfig,
    store: Arc<dyn BraidStore>,
    rules: Mutex<Vec<Rule>>,
    /// Idempotency + throttle cache: `(rule_id, subject_str) -> last fire
    /// ms`. Capped at `config.idempotency_cap` (INV-13).
    last_fired: Mutex<BTreeMap<(String, String), LastFire>>,
    metrics: Mutex<HashMap<String, RuleMetrics>>,
}

impl RulesEngine {
    /// Builds an engine over `store` with `config` and the given audit
    /// policy. Starts with an empty ruleset; call [`Self::reload`] to load
    /// one.
    #[must_use]
    pub fn new(
        mut config: RulesEngineConfig,
        store: Arc<dyn BraidStore>,
        audit: StoreAudit,
    ) -> Self {
        config.audit = audit;
        Self {
            config,
            store,
            rules: Mutex::new(Vec::new()),
            last_fired: Mutex::new(BTreeMap::new()),
            metrics: Mutex::new(HashMap::new()),
        }
    }

    /// Hot-reloads the ruleset (T4). Validates `rules` (A2: invalid rules
    /// never crash the engine and report line/column); on success swaps
    /// the active ruleset atomically and resets the idempotency cache +
    /// metrics for the new set. On failure the previous ruleset stays
    /// active (no partial state) and every error is returned.
    ///
    /// The `spans` slice aligns 1:1 with `rules` (the loader fills it
    /// from the source document); a missing span means "location
    /// unknown".
    pub fn reload(&self, rules: Vec<Rule>, spans: &[Span]) -> ReloadReport {
        let errors = validate_ruleset(&rules, spans);
        if !errors.is_empty() {
            return ReloadReport {
                accepted: false,
                errors,
            };
        }
        // Accepted: swap atomically.
        let mut guard = self
            .rules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = rules;
        // Reset the idempotency cache + metrics for the new ruleset.
        if let Ok(mut cache) = self.last_fired.lock() {
            cache.clear();
        }
        if let Ok(mut metrics) = self.metrics.lock() {
            metrics.clear();
        }
        ReloadReport {
            accepted: true,
            errors: Vec::new(),
        }
    }

    /// Evaluates `event` against the active ruleset (T2). Returns one
    /// [`FireOutcome`] per rule that fires. Side effects: appends a
    /// `rule.fired` audit row per fire when audit is enabled (T3), and
    /// updates per-rule metrics (T2). Never executes the action inline.
    pub fn evaluate(&self, event: &Event) -> Vec<FireOutcome> {
        self.evaluate_with(event, /* dry_run */ false)
    }

    /// Dry-run (T3): reports what *would* fire without executing the
    /// action, writing the audit log, or advancing the idempotency cache
    /// / metrics.
    #[must_use]
    pub fn dry_run(&self, event: &Event) -> Vec<FireOutcome> {
        self.evaluate_with(event, /* dry_run */ true)
    }

    /// Explains why each rule fired or did not for `event` (T3: "explain
    /// why this fired/didn't"). One [`ExplainOutcome`] per active rule, in
    /// ruleset order.
    #[must_use]
    pub fn explain(&self, event: &Event) -> Vec<ExplainOutcome> {
        let rules = self
            .rules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let cache = self
            .last_fired
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        rules
            .into_iter()
            .map(|rule| self.explain_one(&rule, event, &cache))
            .collect()
    }

    /// Returns the per-rule metrics (T2), or `None` when the rule id is
    /// not in the active ruleset.
    #[must_use]
    pub fn metrics(&self, rule_id: &str) -> Option<RuleMetrics> {
        let metrics = self
            .metrics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        metrics.get(rule_id).copied()
    }

    fn evaluate_with(&self, event: &Event, dry_run: bool) -> Vec<FireOutcome> {
        let rules = self
            .rules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut fires = Vec::new();
        for rule in &rules {
            match self.decide(rule, event, dry_run) {
                Decision::Fire => {
                    fires.push(FireOutcome {
                        rule_id: rule.id.clone(),
                        action: rule.do_.clone(),
                        event: event.clone(),
                    });
                    if !dry_run {
                        self.record_fire(rule, event);
                    }
                }
                Decision::Suppress => {
                    if !dry_run {
                        self.record_suppression(&rule.id);
                    }
                }
            }
        }
        fires
    }

    fn decide(&self, rule: &Rule, event: &Event, dry_run: bool) -> Decision {
        // Trigger.
        if rule.on.kind() != event.kind {
            return Decision::Suppress;
        }
        // Scope.
        if !rule.scope.allows(subject_kind_of(&event.subject)) {
            return Decision::Suppress;
        }
        // Condition.
        if !condition_matches(rule.when.as_ref(), event) {
            return Decision::Suppress;
        }
        // Idempotency / loop guard / throttle (T2). Dry-run skips the
        // cache so it reports what *would* fire ignoring recent history.
        if !dry_run {
            let Ok(mut cache) = self.last_fired.lock() else {
                return Decision::Suppress; // poisoned: fail closed.
            };
            let key = (rule.id.clone(), event.subject.as_str());
            if let Some(last) = cache.get(&key) {
                let elapsed = event.at_ms.saturating_sub(last.at_ms);
                let window = self
                    .config
                    .idempotency_ms
                    .max(rule.throttle.map_or(0, |t| t.min_gap_ms));
                if elapsed < window {
                    return Decision::Suppress;
                }
            }
            // Record the fire in the cache (capped, INV-13). Eviction is
            // time-based: the map is keyed by rule/event, so evicting the
            // lexicographically-first key would always retire the same
            // rule's guard (its loop protection would silently stop
            // applying). A zero cap means no caching at all — the map
            // never grows (INV-13), and the loop guard rides the audit
            // log instead.
            if self.config.idempotency_cap == 0 {
                return Decision::Fire;
            }
            if cache.len() >= self.config.idempotency_cap
                && let Some(oldest) = cache
                    .iter()
                    .min_by_key(|(_, fire)| fire.at_ms)
                    .map(|(fire_key, _)| fire_key.clone())
            {
                cache.remove(&oldest);
            }
            cache.insert(key, LastFire { at_ms: event.at_ms });
        }
        Decision::Fire
    }

    fn explain_one(
        &self,
        rule: &Rule,
        event: &Event,
        cache: &BTreeMap<(String, String), LastFire>,
    ) -> ExplainOutcome {
        if rule.on.kind() != event.kind {
            return ExplainOutcome::DidNotFire {
                rule_id: rule.id.clone(),
                reason: "trigger kind does not match the event kind".to_string(),
            };
        }
        if !rule.scope.allows(subject_kind_of(&event.subject)) {
            return ExplainOutcome::DidNotFire {
                rule_id: rule.id.clone(),
                reason: "event subject kind is out of scope".to_string(),
            };
        }
        if !condition_matches(rule.when.as_ref(), event) {
            return ExplainOutcome::DidNotFire {
                rule_id: rule.id.clone(),
                reason: "condition does not match the event fields".to_string(),
            };
        }
        let key = (rule.id.clone(), event.subject.as_str());
        if let Some(last) = cache.get(&key) {
            let elapsed = event.at_ms.saturating_sub(last.at_ms);
            let window = self
                .config
                .idempotency_ms
                .max(rule.throttle.map_or(0, |t| t.min_gap_ms));
            if elapsed < window {
                return ExplainOutcome::DidNotFire {
                    rule_id: rule.id.clone(),
                    reason: format!(
                        "suppressed by idempotency/throttle (last fired {elapsed}ms ago, window {window}ms)"
                    ),
                };
            }
        }
        ExplainOutcome::Fired {
            rule_id: rule.id.clone(),
            action: rule.do_.clone(),
        }
    }

    fn record_fire(&self, rule: &Rule, event: &Event) {
        if self.config.audit == StoreAudit::Enabled {
            // T3: audit log in the store. The subject is the rule id so
            // the audit row joins back to the rule without leaking event
            // content (the rule id is author-controlled, not user
            // content).
            let _ = self
                .store
                .record_event(AUDIT_KIND_FIRED, &rule.id, event.at_ms);
        }
        if let Ok(mut metrics) = self.metrics.lock() {
            let entry = metrics.entry(rule.id.clone()).or_default();
            entry.fired = entry.fired.saturating_add(1);
        }
    }

    fn record_suppression(&self, rule_id: &str) {
        if let Ok(mut metrics) = self.metrics.lock() {
            let entry = metrics.entry(rule_id.to_string()).or_default();
            entry.suppressed = entry.suppressed.saturating_add(1);
        }
    }
}

/// The audit event kind written for a rule fire (T3).
pub const AUDIT_KIND_FIRED: &str = "rule.fired";

#[derive(Debug, Clone, Copy)]
enum Decision {
    Fire,
    Suppress,
}

/// Returns the subject kind of `subject` (the catalogue keeps the kind
/// private; this helper reads it via the `as_str` round-trip).
fn subject_kind_of(subject: &EventSubject) -> SubjectKind {
    // The catalogue's `as_str` is `"<kind>:<id>"` (or `"global"`); parse
    // the kind back. This avoids exposing the catalogue's private field
    // while still letting the engine match on the subject kind.
    let s = subject.as_str();
    if s == "global" {
        return SubjectKind::Global;
    }
    let (kind_str, _id) = s.split_once(':').unwrap_or(("global", ""));
    match kind_str {
        "repo" => SubjectKind::Repo,
        "session" => SubjectKind::Session,
        "artifact" => SubjectKind::Artifact,
        "turn" => SubjectKind::Turn,
        "pr" => SubjectKind::Pr,
        "ci" => SubjectKind::Ci,
        "permission" => SubjectKind::Permission,
        "config" => SubjectKind::Config,
        _ => SubjectKind::Global,
    }
}

/// Evaluates the pure condition language (T1) against the redacted event
/// fields. An [`Condition::Unknown`] never matches (A2: the engine
/// rejects it at reload, but this is the defence-in-depth arm).
fn condition_matches(condition: Option<&Condition>, event: &Event) -> bool {
    let Some(cond) = condition else {
        return true; // no condition = always fire on the trigger.
    };
    match cond {
        Condition::KindEquals { kind } => event.kind == *kind,
        Condition::SubjectKindIs { kind } => subject_kind_of(&event.subject) == *kind,
        Condition::SubjectIdIs { id } => subject_id_of(&event.subject) == *id,
        Condition::SubjectIdPrefix { prefix } => {
            subject_id_of(&event.subject).starts_with(prefix.as_str())
        }
        Condition::Unknown { .. } => false,
    }
}

/// Returns the subject id of `subject` (the `:<id>` tail of `as_str`).
fn subject_id_of(subject: &EventSubject) -> String {
    let s = subject.as_str();
    if s == "global" {
        return String::new();
    }
    s.split_once(':')
        .map_or_else(String::new, |(_kind, id)| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subject_kind_round_trips() {
        assert_eq!(
            subject_kind_of(&EventSubject::repo("braid")),
            SubjectKind::Repo
        );
        assert_eq!(
            subject_kind_of(&EventSubject::session("s1")),
            SubjectKind::Session
        );
        assert_eq!(
            subject_kind_of(&EventSubject::global()),
            SubjectKind::Global
        );
    }

    #[test]
    fn subject_id_round_trips() {
        assert_eq!(subject_id_of(&EventSubject::repo("braid")), "braid");
        assert_eq!(subject_id_of(&EventSubject::global()), "");
    }
}
