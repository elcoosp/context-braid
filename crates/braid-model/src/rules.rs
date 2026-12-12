//! The M178 rules-engine model (`docs/milestones/M178.md` T1): the
//! declarative trigger → condition → action DSL the daemon's
//! [`RulesEngine`](braid_daemon::rules_engine::RulesEngine) evaluates
//! against the M177 event catalogue.
//!
//! > **T1.** Rule DSL in TOML/YAML + JSON Schema (`on`, `when`, `do`,
//! > `throttle`, `scope`); expression language limited to pure functions
//! > over event fields.
//!
//! This module is pure domain: the [`Rule`] shape, the [`Trigger`] /
//! [`Condition`] / [`ActionRef`] / [`Throttle`] / [`Scope`] parts, and the
//! [`RuleError`] validation taxonomy (A2: invalid rules never crash the
//! engine and report line/column). It must never depend on the Tokio
//! runtime or Apple frameworks (the crate boundary from
//! `docs/milestones/M1.md`). The daemon's
//! [`RulesEngine`](braid_daemon::rules_engine::RulesEngine) wraps this
//! model with idempotency, throttling, loop protection, dry-run, explain,
//! audit and hot reload (T2/T3/T4).
//!
//! ## Expression language (T1: "pure functions over event fields")
//!
//! The `when` condition is a small, total, side-effect-free pattern
//! language over the *redacted* event fields only — never over event
//! content (the M177 catalogue carries ids and metadata, never content;
//! INV-11). There is no `eval`, no string interpolation, no shell: a
//! condition is one of `kind_equals`, `subject_kind_is`, `subject_id_is`
//! or `subject_id_prefix`. An unknown condition variant parses to
//! [`Condition::Unknown`] and the engine rejects it with a line/column
//! error (A2) rather than executing it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

// Re-export the event-catalogue kinds the DSL matches on so callers do
// not need a second `use` for the catalogue module.
pub use crate::event_catalogue::{EventKind, SubjectKind};

/// The maximum supported rules-per-engine count (INV-13: bounded). A
/// rules file past this fails validation (A2) rather than loading an
/// unbounded set the engine would scan on every event.
pub const MAX_RULES: usize = 512;

/// The default loop-protection window (T2: "an action causing its own
/// trigger"). A rule whose action would re-fire its own trigger within
/// this many milliseconds of firing is suppressed as a self-loop.
pub const DEFAULT_LOOP_GUARD_MS: u64 = 5_000;

/// The M178 rule DSL (T1): one declarative trigger → condition → action
/// unit. Every field maps 1:1 to the TOML/YAML keys (`on`, `when`, `do`,
/// `throttle`, `scope`) the roadmap names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Rule {
    /// The stable rule id (used as the idempotency + audit key). Must be
    /// non-empty and unique within a ruleset.
    pub id: String,
    /// The trigger (`on`): which catalogue event kind fires this rule.
    pub on: Trigger,
    /// The optional condition (`when`): a pure pattern over the event's
    /// redacted fields. `None` means "always fire on the trigger".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Condition>,
    /// The action (`do`): what the engine emits when the rule fires. The
    /// engine never executes the action inline — it emits an
    /// [`ActionRef`] the daemon's effects executor (and M179's action
    /// library) consumes, so the DSL stays side-effect-free and testable.
    pub do_: ActionRef,
    /// The optional throttle (`throttle`): minimum gap between fires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throttle: Option<Throttle>,
    /// The scope (`scope`): which subject kinds the rule matches.
    #[serde(default)]
    pub scope: Scope,
}

/// The trigger (`on`): the catalogue event kind that fires the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Trigger(pub EventKind);

impl Trigger {
    /// Builds a trigger for `kind`.
    #[must_use]
    pub fn new(kind: EventKind) -> Self {
        Self(kind)
    }

    /// The event kind this trigger matches.
    #[must_use]
    pub fn kind(self) -> EventKind {
        self.0
    }
}

/// The pure condition language (`when`, T1): a total, side-effect-free
/// pattern over the redacted event fields. There is no escape hatch — an
/// unknown shape is [`Condition::Unknown`] and the engine rejects it
/// (A2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Condition {
    /// `event.kind == <kind>` (redundant with the trigger but legal for
    /// self-documenting rules).
    KindEquals { kind: EventKind },
    /// `event.subject.kind == <kind>`.
    SubjectKindIs { kind: SubjectKind },
    /// `event.subject.id == <id>`.
    SubjectIdIs { id: String },
    /// `event.subject.id.starts_with(<prefix>)`.
    SubjectIdPrefix { prefix: String },
    /// An unknown/unsupported condition (A2: the engine reports this with
    /// a line/column and never executes it). The raw shape is kept so the
    /// error message names the offending variant.
    Unknown { raw: String },
}

/// The action reference (`do`, T1): the side-effect-free declaration of
/// what the engine emits when the rule fires. The M179 action library
/// resolves [`ActionRef::name`] to a concrete action; the engine itself
/// never executes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ActionRef {
    /// The action name (e.g. `"notify"`, `"focus_session"`). Resolved by
    /// the M179 action library.
    pub name: String,
    /// The opaque argument string the action interprets (e.g. a message
    /// template, a session id). The DSL does not parse it — the action
    /// library owns the schema (M179 T2).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arg: String,
}

impl ActionRef {
    /// Builds an action reference.
    #[must_use]
    pub fn new(name: &str, arg: &str) -> Self {
        Self {
            name: name.to_string(),
            arg: arg.to_string(),
        }
    }
}

/// The throttle (`throttle`, T1): the minimum gap between fires of the
/// same rule for the same subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Throttle {
    /// The minimum gap in milliseconds.
    pub min_gap_ms: u64,
}

impl Throttle {
    /// Builds a throttle with the given minimum gap.
    #[must_use]
    pub fn new(min_gap_ms: u64) -> Self {
        Self { min_gap_ms }
    }
}

/// The scope (`scope`, T1): which subject kinds the rule matches. An
/// empty set means "all subject kinds" (the default).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Scope {
    /// The subject kinds this rule is limited to. Empty = all kinds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subject_kinds: Vec<SubjectKind>,
}

impl Scope {
    /// Builds an unscoped rule (matches every subject kind).
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// Builds a rule scoped to `kinds`.
    #[must_use]
    pub fn only(kinds: &[SubjectKind]) -> Self {
        Self {
            subject_kinds: kinds.to_vec(),
        }
    }

    /// Returns `true` when `kind` is in scope (or the scope is empty).
    #[must_use]
    pub fn allows(&self, kind: SubjectKind) -> bool {
        self.subject_kinds.is_empty() || self.subject_kinds.contains(&kind)
    }
}

/// A line/column source span (A2: "report line/column"). The DSL is
/// TOML/YAML; the loader fills these from the document so a validation
/// error points at the offending rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct Span {
    /// 1-based line.
    pub line: u32,
    /// 1-based column.
    pub col: u32,
}

impl Span {
    /// Builds a span.
    #[must_use]
    pub fn new(line: u32, col: u32) -> Self {
        Self { line, col }
    }
}

/// A validation error (A2: "Invalid rules never crash the engine and
/// report line/column"). One [`RuleError`] per offending rule; the loader
/// collects them all so a single reload surfaces every problem at once
/// (T4: "validation errors surfaced precisely").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuleError {
    /// The offending rule id, or empty if the id itself was missing.
    pub id: String,
    /// What is wrong.
    pub kind: RuleErrorKind,
    /// Where in the source document (A2: line/column).
    pub span: Span,
}

/// The validation-error taxonomy (A2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuleErrorKind {
    /// The rule id is missing or empty.
    EmptyId,
    /// The rule id is duplicated within the ruleset.
    DuplicateId,
    /// The `when` condition is an unsupported/unknown shape.
    UnknownCondition,
    /// The action name is missing or empty.
    EmptyAction,
    /// The throttle gap is zero (use `None` to disable throttling).
    ZeroThrottle,
    /// The ruleset exceeds [`MAX_RULES`] (INV-13).
    TooManyRules,
}

/// Validates a ruleset (A2: invalid rules never crash the engine).
///
/// Returns every error found (not just the first) so a hot reload surfaces
/// the whole problem set at once (T4). A ruleset with no errors returns
/// an empty vector. The `spans` slice aligns 1:1 with `rules` (the
/// loader fills it from the document); a span of all-zeros means "source
/// location unknown".
///
/// # Errors
///
/// This function itself never errors (it never panics): it returns the
/// list of problems. The caller decides whether an empty list means
/// "accept" (the engine's contract).
#[must_use]
pub fn validate(rules: &[Rule], spans: &[Span]) -> Vec<RuleError> {
    let mut errors = Vec::new();
    if rules.len() > MAX_RULES {
        errors.push(RuleError {
            id: String::new(),
            kind: RuleErrorKind::TooManyRules,
            span: spans.first().copied().unwrap_or_default(),
        });
    }
    let mut seen_ids = std::collections::HashSet::new();
    for (idx, rule) in rules.iter().enumerate() {
        let span = spans.get(idx).copied().unwrap_or_default();
        if rule.id.trim().is_empty() {
            errors.push(RuleError {
                id: String::new(),
                kind: RuleErrorKind::EmptyId,
                span,
            });
            continue;
        }
        if !seen_ids.insert(rule.id.clone()) {
            errors.push(RuleError {
                id: rule.id.clone(),
                kind: RuleErrorKind::DuplicateId,
                span,
            });
        }
        if matches!(rule.when, Some(Condition::Unknown { .. })) {
            errors.push(RuleError {
                id: rule.id.clone(),
                kind: RuleErrorKind::UnknownCondition,
                span,
            });
        }
        if rule.do_.name.trim().is_empty() {
            errors.push(RuleError {
                id: rule.id.clone(),
                kind: RuleErrorKind::EmptyAction,
                span,
            });
        }
        if let Some(throttle) = rule.throttle
            && throttle.min_gap_ms == 0
        {
            errors.push(RuleError {
                id: rule.id.clone(),
                kind: RuleErrorKind::ZeroThrottle,
                span,
            });
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: &str) -> Rule {
        Rule {
            id: id.to_string(),
            on: Trigger::new(EventKind::CiFailed),
            when: None,
            do_: ActionRef::new("notify", "ci failed"),
            throttle: None,
            scope: Scope::all(),
        }
    }

    #[test]
    fn validate_accepts_a_clean_ruleset() {
        let rules = vec![rule("r1"), rule("r2")];
        let spans = vec![Span::new(1, 1), Span::new(5, 1)];
        let errors = validate(&rules, &spans);
        assert_eq!(errors.len(), 0, "clean ruleset has no errors: {errors:?}");
    }

    #[test]
    fn validate_reports_empty_id_with_line_col() {
        let rules = vec![rule("")];
        let spans = vec![Span::new(7, 3)];
        let errs = validate(&rules, &spans);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].kind, RuleErrorKind::EmptyId);
        assert_eq!(errs[0].span, Span::new(7, 3));
    }

    #[test]
    fn validate_reports_duplicate_and_unknown_condition_together() {
        // A2: "Invalid rules never crash the engine and report
        // line/column." Two problems in one ruleset surface together.
        let mut r1 = rule("dup");
        r1.when = Some(Condition::Unknown {
            raw: "shell_out".to_string(),
        });
        let rules = vec![r1, rule("dup")];
        let spans = vec![Span::new(2, 1), Span::new(9, 1)];
        let errs = validate(&rules, &spans);
        assert!(
            errs.iter()
                .any(|e| e.kind == RuleErrorKind::UnknownCondition)
        );
        assert!(errs.iter().any(|e| e.kind == RuleErrorKind::DuplicateId));
    }
}
