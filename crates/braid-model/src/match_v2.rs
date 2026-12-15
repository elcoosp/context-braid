//! The M69 matching engine (T1/T2, `docs/milestones/M69.md`): a multi-signal
//! scorer that produces a confidence and a human-readable explanation per
//! candidate, and handles ambiguity explicitly.
//!
//! > **T1.** Signals: explicit user binding (strongest), absolute/relative
//! > path mentions, remote `owner/repo` mentions, branch names,
//! > package/crate/module names from manifests, window titles, opener-tab
//! > inheritance, recency of repo activity; each with weight and decay.
//! > **T2.** Output `{repo, confidence, reasons[], alternatives[]}`;
//! > threshold policy: bind only above confidence θ, otherwise show
//! > "unassigned — pick a repo".
//!
//! Every signal has a fixed weight (documented per constant below) and the
//! recency signal decays with a 6-hour half-life. The engine ranks
//! candidates on uncapped evidence sums, reports the confidence capped at
//! 0.99, and refuses to guess: when the top two candidates sit within the
//! ambiguity epsilon the decision is [`MatchDecision::Ambiguous`] (A1:
//! "ambiguous cases are surfaced, not guessed"), never a length tie-break.
//!
//! The legacy [`crate::matching::match_tab_to_repo`] delegates to
//! [`match_tab_v2`] so the dashboard, the alert path and the shim share one
//! engine; the M0/H-061 and M43 pinned corpora in `src/matching_tests.rs`
//! keep their behavior through it.

// Mechanical M1 A3 split: the pure evidence/scoring helpers live in the
// sibling file (`match_v2_evidence.rs`), same tree as the engine and its
// tests; the public paths are unchanged — this module re-exports what the
// scorer and the test modules use.
#[path = "match_v2_evidence.rs"]
mod evidence;

/// The M80 key-prefix helper, re-exported at the engine's path for the
/// matching-signal consumers (tests, the daemon's assembly).
pub use crate::issues::issue_key_prefixes;

use evidence::{
    Evidence, branch_mentions, count_leaf_path_hits, count_whole_word_matches,
    has_owner_repo_mention, hit_bonus, recency_decay, specificity_bonus,
};

use crate::corrections::{
    ALIAS_SIGNAL_BASE, ConversationKey, CorrectionAction, CorrectionLayer, LearnedAliases,
};
use crate::domain::TabContextPayload;
use crate::issues::{IssueLinkConfig, key_prefix, parse_issue_keys};
use crate::match_embedding::{EMBEDDING_SIGNAL_WEIGHT, EmbeddingHit, RepoEmbeddings};
use crate::projects::ProjectDirectory;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// Bind threshold θ (T2): candidates below this confidence stay unassigned.
pub const BIND_CONFIDENCE: f64 = 0.60;
/// Ambiguity epsilon: when the top two candidates sit closer than this the
/// evidence is symmetric and the engine refuses to guess (A1).
pub const AMBIGUITY_EPSILON: f64 = 0.10;
/// Alternatives below this confidence carry no explanatory value and are
/// dropped from the reported `alternatives` list.
pub const MIN_ALTERNATIVE_CONFIDENCE: f64 = 0.15;
/// Reported confidences cap (a sum of signals saturates here).
const CONFIDENCE_CAP: f64 = 0.99;

/// Explicit user binding (M70 plugs the persisted corrections in here):
/// the strongest signal, decisive like the M43 task hints.
const USER_BINDING_WEIGHT: f64 = 1.0;
/// The coding-task `owner/repo` hint names the repository outright (M43:
/// "the page itself declares what it works on — stronger than any haystack
/// heuristic").
const TASK_HINT_WEIGHT: f64 = 0.98;
/// The candidate's full repository path appears in the evidence (the M68
/// worktree-aware containment rule, worktree paths are longer than the
/// parent's).
const FULL_PATH_WEIGHT: f64 = 0.85;
/// A whitespace token ends with the repository name after the last `/`
/// (the M0 path-leaf rule, `docs/milestones/M0.md` H-061).
const PATH_LEAF_WEIGHT: f64 = 0.75;
/// Extra path-leaf hits keep adding evidence (capped).
const PATH_LEAF_CAP: f64 = 0.95;
/// A `seg/name` slash mention (remote `owner/repo` shape, T1) on top of a
/// word hit: the namespaced form is far more deliberate than a bare word.
const OWNER_REPO_BUMP: f64 = 0.20;
/// A whole-word title hit.
const TITLE_WORD_WEIGHT: f64 = 0.50;
/// A whole-word snippet hit.
const SNIPPET_WORD_WEIGHT: f64 = 0.40;
/// A whole-word URL hit.
const URL_WORD_WEIGHT: f64 = 0.50;
/// A branch-field token hit (M58: the reporter's checked-out branch).
const BRANCH_WORD_WEIGHT: f64 = 0.45;
/// A package/crate name from the caller-supplied intel map (T1
/// "package/crate/module names"; the daemon feeds the map where cheap,
/// tests exercise the signal).
const PACKAGE_WORD_WEIGHT: f64 = 0.55;
/// Word hits beyond the first add less (diminishing evidence).
const EXTRA_WORD_WEIGHT: f64 = 0.10;
/// The branch's ticket key names the repository through the M69 package
/// intel (M80 T3): corroborating evidence, below θ alone.
const ISSUE_KEY_WEIGHT: f64 = 0.50;
/// Opener-tab inheritance, scoped to the exact browser window (H-061).
const OPENER_WEIGHT: f64 = 0.62;
/// Maximum recency bump (T1 "recency of repo activity … with decay");
/// decays with a 6-hour half-life, floor at 1% of the bump.
const RECENCY_BUMP: f64 = 0.15;
const RECENCY_HALF_LIFE_HOURS: u64 = 6;
const RECENCY_FLOOR: f64 = 0.01;
/// Word-channel contributions for short generic names (`cli`, `app`, …)
/// only count when local path evidence fired too (H-061 carried into v2).
const GENERIC_NAME_LEN: usize = 5;

/// One scored candidate with its human-readable reasons.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchCandidate {
    /// The repository name (the discovery key).
    pub repo: String,
    /// Confidence in `[0, 0.99]`: the capped evidence sum.
    pub confidence: f64,
    /// Human-readable explanation fragments, one per contributing signal
    /// (A2: the UI "Why is this here?" data).
    pub reasons: Vec<String>,
}

/// A bound match with its explanation (T2 output shape).
#[derive(Debug, Clone, PartialEq)]
pub struct MatchOutcome {
    /// The repository the tab binds to.
    pub repo: String,
    /// Confidence in `[0, 0.99]`.
    pub confidence: f64,
    /// Why this repository won (A2: rides the dashboard data).
    pub reasons: Vec<String>,
    /// The runner-up candidates worth surfacing, strongest first.
    pub alternatives: Vec<MatchCandidate>,
}

/// The explicit decision (T2 threshold policy + A1 ambiguity policy).
#[derive(Debug, Clone, PartialEq)]
pub enum MatchDecision {
    /// One candidate cleared θ with a clear margin over the runner-up.
    Bind(MatchOutcome),
    /// The top candidates are within the epsilon: surfaced, never guessed.
    Ambiguous(Vec<MatchCandidate>),
    /// Nothing reached θ: "unassigned — pick a repo".
    Unassigned,
}

/// Recency of repository activity (T1): the last time the daemon saw each
/// repository being worked on, and the clock to age it against.
#[derive(Debug, Clone, Default)]
pub struct RepoRecency {
    /// The epoch-ms stamp the decay is computed from (fake clock in tests).
    pub now_ms: u64,
    /// Repo name → last activity epoch-ms; absent repos get no bump.
    pub last_activity_ms: BTreeMap<String, u64>,
}

/// Per-repository caller-supplied intel (T1 "package/crate/module names
/// from manifests"). The daemon fills what it has cheaply; unknown names
/// simply contribute nothing.
#[derive(Debug, Clone, Default)]
pub struct RepoIntel {
    /// Repo name → package/crate/module names to recognize in evidence.
    pub packages: BTreeMap<String, Vec<String>>,
}

/// Everything one [`match_tab_v2`] call scores against. Build with
/// [`MatchContext::new`] and attach the optional inputs; fields are public
/// so callers can override single cases (e.g. a per-conversation user
/// binding).
pub struct MatchContext<'a, S: std::hash::BuildHasher = std::collections::hash_map::RandomState> {
    /// `(repo name, repo path)` candidates, as the discovery engine emits.
    pub repos: &'a [(String, PathBuf)],
    /// The window-scoped opener bindings: `(browser, window_id,
    /// opener_tab_id)` → repo (H-061 scoping).
    pub inherited: &'a HashMap<(String, i64, i64), String, S>,
    /// The conversation's explicit user binding, when one exists (M70 seam;
    /// `None` until the corrections layer provides one).
    pub user_binding: Option<&'a str>,
    /// Repository activity recency; `None` disables the decay bump.
    pub recency: Option<&'a RepoRecency>,
    /// Package-name intel; `None` disables the package signal.
    pub intel: Option<&'a RepoIntel>,
    /// The learned aliases (M70 T2); `None` disables the alias channel.
    pub aliases: Option<&'a LearnedAliases>,
    /// The persisted user corrections (M70 T1); `None` disables the
    /// correction policy.
    pub corrections: Option<&'a CorrectionLayer>,
    /// The declared project aliases (M71 T3); `None` disables the channel.
    pub projects: Option<&'a ProjectDirectory>,
    /// Extra configured issue-key prefixes (M80 T1 "with configurable
    /// patterns"); `None` keeps the built-in tracker shapes only.
    pub issue_prefixes: Option<&'a [String]>,
    /// The M190 opt-in vocabulary-embedding channel (`docs/milestones/
    /// M190.md` T3 "Strictly opt-in and local"): attached only when the
    /// `[matching].embedding_signal` config opt-in is on; `None` (the
    /// default) scores exactly like the M69 engine.
    pub embeddings: Option<&'a RepoEmbeddings>,
}

impl<'a, S: std::hash::BuildHasher> MatchContext<'a, S> {
    /// A context over the given candidates and opener bindings with no
    /// user binding, recency or intel. Attach the optional inputs with
    /// [`MatchContext::recency`] and [`MatchContext::intel`].
    pub fn new(
        repos: &'a [(String, PathBuf)],
        inherited: &'a HashMap<(String, i64, i64), String, S>,
    ) -> Self {
        Self {
            repos,
            inherited,
            user_binding: None,
            recency: None,
            intel: None,
            aliases: None,
            projects: None,
            corrections: None,
            issue_prefixes: None,
            embeddings: None,
        }
    }

    /// Builder-style recency attach for chained construction.
    #[must_use]
    pub fn recency(mut self, recency: &'a RepoRecency) -> Self {
        self.recency = Some(recency);
        self
    }

    /// Builder-style intel attach for chained construction.
    #[must_use]
    pub fn intel(mut self, intel: &'a RepoIntel) -> Self {
        self.intel = Some(intel);
        self
    }

    /// Builder-style learned-alias attach for chained construction (M70).
    #[must_use]
    pub fn aliases(mut self, aliases: &'a LearnedAliases) -> Self {
        self.aliases = Some(aliases);
        self
    }

    /// Builder-style project-directory attach for chained construction
    /// (M71 T3: the declared project-alias channel).
    #[must_use]
    pub fn projects(mut self, projects: &'a ProjectDirectory) -> Self {
        self.projects = Some(projects);
        self
    }

    /// Builder-style corrections attach for chained construction (M70 T1:
    /// the persisted correction layer — pin/never/ignore decide before
    /// the heuristics).
    #[must_use]
    pub fn corrections(mut self, corrections: &'a CorrectionLayer) -> Self {
        self.corrections = Some(corrections);
        self
    }

    /// Builder-style issue-key prefix attach (M80 T1: the configured
    /// custom prefixes extend the tracker shapes the engine recognizes).
    #[must_use]
    pub fn issue_prefixes(mut self, prefixes: &'a [String]) -> Self {
        self.issue_prefixes = Some(prefixes);
        self
    }

    /// Builder-style vocabulary-embedding attach (M190 T3: the opt-in
    /// local channel — the daemon attaches only when
    /// `[matching].embedding_signal` is enabled).
    #[must_use]
    pub fn embeddings(mut self, embeddings: &'a RepoEmbeddings) -> Self {
        self.embeddings = Some(embeddings);
        self
    }
}

/// Scores one candidate: accumulates the weighted signal contributions and
/// their reasons. Returns `None` when nothing fired.
fn score_candidate<S: std::hash::BuildHasher>(
    name: &str,
    path: &std::path::Path,
    tab: &TabContextPayload,
    ev: &Evidence,
    ctx: &MatchContext<'_, S>,
) -> Option<(String, f64, Vec<String>)> {
    let name_lower = name.to_lowercase();
    if name_lower.is_empty() {
        return None;
    }
    let generic = name_lower.len() < GENERIC_NAME_LEN;
    let bonus = specificity_bonus(&name_lower);
    let mut confidence = 0.0;
    let mut reasons: Vec<String> = Vec::new();
    let mut path_evidence = false;

    // Path-leaf tokens (M0 H-061 rule) — computed first: for generic
    // short names they are the gate every other path-shaped signal needs.
    let leaf_hits = count_leaf_path_hits(&ev.combined, &name_lower);

    // Full-path containment (M68): the candidate's own path mentioned in
    // the evidence, worktree paths tried through the caller's candidates.
    // Generic names need a leaf hit too (M0 c28 policy: an intermediate
    // path segment inside a longer file URL is not leaf evidence for
    // `cli`/`app`-class names).
    let path_str = path.to_string_lossy().to_lowercase();
    if !path_str.is_empty() && ev.combined.contains(&path_str) && (!generic || leaf_hits > 0) {
        path_evidence = true;
        confidence += FULL_PATH_WEIGHT;
        reasons.push(format!("path mentions {}", path.display()));
    }

    // Path-leaf tokens (M0 H-061 rule).
    if leaf_hits > 0 {
        path_evidence = true;
        confidence += (PATH_LEAF_WEIGHT + hit_bonus(leaf_hits - 1)).min(PATH_LEAF_CAP);
        reasons.push(format!("path mentions {name} ({leaf_hits} leaf hit(s))"));
    }

    // Whole-word hits per channel. Generic names need path evidence first.
    if !generic || path_evidence {
        let title_hits = count_whole_word_matches(&ev.title, &name_lower);
        if title_hits > 0 {
            confidence += TITLE_WORD_WEIGHT + hit_bonus(title_hits - 1) + bonus;
            reasons.push(format!("title mentions {name}"));
        }
        let snippet_hits = count_whole_word_matches(&ev.snippet, &name_lower);
        if snippet_hits > 0 {
            confidence += SNIPPET_WORD_WEIGHT + hit_bonus(snippet_hits - 1) + bonus;
            reasons.push(format!("snippet mentions {name}"));
        }
        let url_hits = count_whole_word_matches(&ev.url, &name_lower);
        if url_hits > 0 {
            confidence += URL_WORD_WEIGHT + hit_bonus(url_hits - 1) + bonus;
            reasons.push(format!("url mentions {name}"));
        }
        if !ev.branch.is_empty() && branch_mentions(&ev.branch, &name_lower) {
            confidence += BRANCH_WORD_WEIGHT + bonus;
            reasons.push(format!(
                "branch {} mentions {name}",
                tab.branch.as_deref().unwrap_or_default()
            ));
        }
        // Remote owner/repo shape (T1): `acme/name`-style mentions.
        if has_owner_repo_mention(&ev.combined, &name_lower) {
            confidence += OWNER_REPO_BUMP;
            reasons.push(format!("owner/repo mention of {name}"));
        }
        // Package/crate names from the caller's intel map (T1).
        if let Some(intel) = ctx.intel
            && let Some(packages) = intel.packages.get(name)
        {
            for package in packages {
                let pkg_lower = package.to_lowercase();
                if count_whole_word_matches(&ev.combined, &pkg_lower) > 0 {
                    confidence += PACKAGE_WORD_WEIGHT + bonus;
                    reasons.push(format!("package {package} belongs to {name}"));
                    break;
                }
            }
        }
        // Learned aliases (M70 T2): a title/evidence token the user taught
        // the daemon to associate with this repository, scaled by its
        // logistic weight — a half-trusted alias stays below the threshold.
        if let Some(aliases) = ctx.aliases {
            for entry in aliases.entries() {
                if entry.repo == name {
                    let alias_lower = entry.alias.to_lowercase();
                    if count_whole_word_matches(&ev.combined, &alias_lower) > 0 {
                        confidence += ALIAS_SIGNAL_BASE * entry.weight;
                        reasons.push(format!("learned alias '{}' names {name}", entry.alias));
                        break;
                    }
                }
            }
        }
        // Declared project aliases (M71 T3): the group's alias is user
        // data, so it carries the full declared weight — evidence naming
        // "billing" lifts the invoice-api repo it belongs to.
        if let Some(projects) = ctx.projects {
            for (alias, group_name) in projects.aliases_for(name) {
                if count_whole_word_matches(&ev.combined, alias) > 0 {
                    confidence += ALIAS_SIGNAL_BASE;
                    reasons.push(format!(
                        "project alias '{alias}' names {name} (project {group_name})"
                    ));
                    break;
                }
            }
        }
    }

    // M80 T3: the branch's ticket keys name their repository through the
    // M69 package intel (or a repo literally named after the key's
    // project prefix). A deliberate, namespaced claim — so unlike the
    // word channels it is not gated behind path evidence — but still
    // corroborating only (below θ alone, like the recency bump).
    for key in &ev.issue_keys {
        let Some(prefix) = key_prefix(key) else {
            continue;
        };
        let prefix_lower = prefix.to_lowercase();
        let package_hit = ctx
            .intel
            .and_then(|intel| intel.packages.get(name))
            .is_some_and(|packages| {
                packages
                    .iter()
                    .any(|package| package.to_lowercase() == prefix_lower)
            });
        if name_lower == prefix_lower || package_hit {
            confidence += ISSUE_KEY_WEIGHT;
            reasons.push(format!("issue key {} names {name}", key.key));
            break;
        }
    }

    // M190 T1 (`docs/milestones/M190.md`): the opt-in local vocabulary-
    // embedding channel — a weak topical signal ("similar to README
    // topic: …") that fires when lexical evidence is thin (the evidence
    // describes a project's purpose instead of its name). The
    // contribution is capped strictly below the bind threshold θ so the
    // channel corroborates and surfaces, never binds alone; and it only
    // exists when the caller attached the embeddings (the
    // `[matching].embedding_signal` opt-in — absent, the engine scores
    // exactly like M69).
    if let Some(embeddings) = ctx.embeddings
        && let Some(EmbeddingHit { score, topic }) = embeddings.similarity(name, &ev.combined)
    {
        confidence += EMBEDDING_SIGNAL_WEIGHT * score;
        reasons.push(format!("similar to README topic: {topic}"));
    }

    // Opener-tab inheritance (T1), scoped to the exact browser window
    // (H-061): the tab opened from a bound parent inherits that parent's
    // repository as weak-but-sufficient evidence — the contribution lands
    // on the inherited candidate only.
    if let Some(opener) = tab.opener_tab_id
        && let Some(parent) = ctx
            .inherited
            .get(&(tab.browser.clone(), tab.window_id, opener))
        // The inherited keys carry the raw discovery name; compare
        // case-insensitively so mixed-case repo names inherit too.
        && parent.to_lowercase() == name_lower
    {
        confidence += OPENER_WEIGHT;
        reasons.push(format!("opened from tab {opener}"));
    }

    // Recency of repo activity (T1): a bump with decay, never sole evidence.
    if confidence > 0.0
        && let Some(recency) = ctx.recency
        && let Some(last) = recency.last_activity_ms.get(name)
        && recency.now_ms >= *last
    {
        let bump = RECENCY_BUMP * recency_decay(recency.now_ms - last);
        if bump > 0.0 {
            confidence += bump;
            reasons.push("repository active recently".to_string());
        }
    }

    if confidence <= 0.0 {
        return None;
    }
    Some((name.to_string(), confidence, reasons))
}

/// Scores every non-`excluded` candidate and returns those worth
/// surfacing, strongest first (confidence capped for reporting). `never`
/// carries the M70 "not repo X" rejection — that candidate never surfaces.
fn ranked_alternatives<S: std::hash::BuildHasher>(
    tab: &TabContextPayload,
    ev: &Evidence,
    ctx: &MatchContext<'_, S>,
    excluded: &str,
    never: Option<&str>,
) -> Vec<MatchCandidate> {
    let mut alternatives = Vec::new();
    for (name, path) in ctx.repos {
        if name == excluded || Some(name.as_str()) == never {
            continue;
        }
        if let Some((repo, confidence, reasons)) = score_candidate(name, path, tab, ev, ctx)
            && confidence >= MIN_ALTERNATIVE_CONFIDENCE
        {
            // Sort on the uncapped sum (the `candidate_order` contract:
            // "uncapped sums rank before capping"), cap only for reporting.
            alternatives.push(MatchCandidate {
                repo,
                confidence,
                reasons,
            });
        }
    }
    alternatives.sort_by(candidate_order);
    for alternative in &mut alternatives {
        alternative.confidence = alternative.confidence.min(CONFIDENCE_CAP);
    }
    alternatives
}

/// Deterministic candidate ordering: confidence desc (uncapped sums rank
/// before capping), then longer name first (M0 determinism), then name.
fn candidate_order(a: &MatchCandidate, b: &MatchCandidate) -> std::cmp::Ordering {
    b.confidence
        .total_cmp(&a.confidence)
        .then_with(|| b.repo.len().cmp(&a.repo.len()))
        .then_with(|| a.repo.cmp(&b.repo))
}

/// The M69 engine (T1/T2): scores every candidate, then applies the
/// threshold and ambiguity policy.
#[must_use]
pub fn match_tab_v2<S: std::hash::BuildHasher>(
    tab: &TabContextPayload,
    ctx: &MatchContext<'_, S>,
) -> MatchDecision {
    let mut ev = Evidence::from_tab(tab);
    // M80 T1: the configured custom prefixes re-shape the key parse (the
    // default tracker shapes were already parsed with the evidence).
    if let Some(extra) = ctx.issue_prefixes {
        ev.issue_keys = parse_issue_keys(
            tab.branch.as_deref().unwrap_or_default(),
            &IssueLinkConfig {
                enabled: true,
                custom_prefixes: extra.to_vec(),
                ..IssueLinkConfig::default()
            },
        );
    }

    // M70 T1: the persisted corrections decide before any heuristic —
    // "Ignore this tab" never matches, "Pin this conversation" is the
    // strongest signal, "This is not repo X" removes the candidate.
    let key = ConversationKey::for_tab(&tab.browser, tab.conversation_id.as_deref(), &tab.url);
    let (correction_binding, never, ignored) =
        ctx.corrections.map_or((None, None, false), |layer| {
            match layer.get(&key).map(|correction| &correction.action) {
                Some(CorrectionAction::Pin { repo }) => (Some(repo.as_str()), None, false),
                Some(CorrectionAction::Never { repo }) => (None, Some(repo.as_str()), false),
                Some(CorrectionAction::Ignore) => (None, None, true),
                None => (None, None, false),
            }
        });
    if ignored {
        return MatchDecision::Unassigned;
    }

    // T1 strongest signal: the explicit user binding, fed by the callers
    // or by the M70 pin correction. Decisive like the task hints.
    if let Some(bound) = ctx.user_binding.or(correction_binding)
        && ctx.repos.iter().any(|(name, _)| name == bound)
    {
        let alternatives = ranked_alternatives(tab, &ev, ctx, bound, never);
        return MatchDecision::Bind(MatchOutcome {
            repo: bound.to_string(),
            // The type contract caps reported confidence at 0.99 even for
            // the decisive user binding.
            confidence: USER_BINDING_WEIGHT.min(CONFIDENCE_CAP),
            reasons: vec!["user pinned this conversation".to_string()],
            alternatives,
        });
    }

    // M43 task hints: the page declares what it works on; a hint whose
    // owner/repo leaf names a local repository wins outright (pinned).
    if let Some(task) = &tab.task
        && let Some(repo_ref) = &task.repo_ref
    {
        let leaf = repo_ref
            .trim()
            .rsplit_once('/')
            .map_or(repo_ref.trim(), |(_, leaf)| leaf);
        let leaf_lower = leaf.to_lowercase();
        if !leaf_lower.is_empty() {
            let mut best: Option<&(String, PathBuf)> = None;
            for candidate in ctx.repos {
                if candidate.0.to_lowercase() == leaf_lower
                    && best
                        .as_ref()
                        .is_none_or(|(name, _)| candidate.0.len() > name.len())
                {
                    best = Some(candidate);
                }
            }
            if let Some((name, _)) = best
                && Some(name.as_str()) != never
            {
                let repo = name.clone();
                let alternatives = ranked_alternatives(tab, &ev, ctx, &repo, never);
                return MatchDecision::Bind(MatchOutcome {
                    repo,
                    confidence: TASK_HINT_WEIGHT,
                    reasons: vec![format!("coding task names {repo_ref}")],
                    alternatives,
                });
            }
        }
    }

    // Haystack scoring across every candidate (the M70-rejected repo is
    // not a candidate).
    let mut scored: Vec<MatchCandidate> = Vec::new();
    for (name, path) in ctx.repos {
        if Some(name.as_str()) == never {
            continue;
        }
        if let Some((repo, confidence, reasons)) = score_candidate(name, path, tab, &ev, ctx) {
            scored.push(MatchCandidate {
                repo,
                confidence,
                reasons,
            });
        }
    }
    scored.sort_by(candidate_order);

    let Some(top) = scored.first() else {
        return MatchDecision::Unassigned;
    };
    if top.confidence < BIND_CONFIDENCE {
        return MatchDecision::Unassigned;
    }
    if let Some(second) = scored.get(1)
        && top.confidence - second.confidence < AMBIGUITY_EPSILON
    {
        // A1: ambiguous cases are surfaced, not guessed. Report every
        // candidate close enough to matter, strongest first.
        let tied: Vec<MatchCandidate> = scored
            .iter()
            .filter(|c| top.confidence - c.confidence < AMBIGUITY_EPSILON)
            .cloned()
            .map(|mut c| {
                c.confidence = c.confidence.min(CONFIDENCE_CAP);
                c
            })
            .collect();
        return MatchDecision::Ambiguous(tied);
    }
    let alternatives: Vec<MatchCandidate> = scored
        .iter()
        .skip(1)
        .filter(|c| c.confidence >= MIN_ALTERNATIVE_CONFIDENCE)
        .map(|c| MatchCandidate {
            confidence: c.confidence.min(CONFIDENCE_CAP),
            ..c.clone()
        })
        .collect();
    MatchDecision::Bind(MatchOutcome {
        repo: top.repo.clone(),
        confidence: top.confidence.min(CONFIDENCE_CAP),
        reasons: top.reasons.clone(),
        alternatives,
    })
}

/// The M69 engine unit tests (`#[path]` module, same tree as the engine).
#[cfg(test)]
#[path = "match_v2_tests.rs"]
mod tests;
