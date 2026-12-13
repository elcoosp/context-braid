//! The `match_v2.rs` unit tests (M69 T1/T2; loaded via `#[path]` so the
//! engine and its tests stay in one module tree). The ≥ 300-case labeled
//! evaluation corpus lives in `tests/match_corpus.rs`; these tests pin the
//! individual signal behaviors the corpus composes.

use super::*;
use crate::domain::{AgentStatus, TaskHints, TaskPhase};
use std::collections::HashMap;
use std::sync::LazyLock;

/// A shared empty opener-binding map: `&'static`, so `MatchContext` can
/// borrow it without a temporary.
static EMPTY_INHERITED: LazyLock<HashMap<(String, i64, i64), String>> = LazyLock::new(HashMap::new);

fn none() -> &'static HashMap<(String, i64, i64), String> {
    &EMPTY_INHERITED
}

fn tab(url: &str, title: &str, snippet: &str) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 3,
        tab_id: 9,
        opener_tab_id: None,
        incognito: false,
        url: url.into(),
        title: title.into(),
        context_snippet: snippet.into(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 100,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn with_branch(mut t: TabContextPayload, branch: &str) -> TabContextPayload {
    t.branch = Some(branch.into());
    t
}

fn with_task(mut t: TabContextPayload, repo_ref: &str) -> TabContextPayload {
    t.task = Some(TaskHints {
        task_id: "42".into(),
        phase: TaskPhase::Running,
        repo_ref: Some(repo_ref.into()),
        branch: None,
        pr_url: None,
        progress: None,
    });
    t
}

fn repos() -> Vec<(String, PathBuf)> {
    vec![
        ("cli".into(), PathBuf::from("/repos/cli")),
        (
            "guiwright".into(),
            PathBuf::from("/Users/dev/repos/guiwright"),
        ),
        ("oxide-core".into(), PathBuf::from("/repos/oxide-core")),
        (
            "notes-app-server".into(),
            PathBuf::from("/repos/notes-app-server"),
        ),
    ]
}

fn bind_repo(decision: MatchDecision) -> String {
    match decision {
        MatchDecision::Bind(outcome) => outcome.repo,
        MatchDecision::Ambiguous(candidates) => {
            panic!("expected a bind, got ambiguous: {candidates:?}")
        }
        MatchDecision::Unassigned => panic!("expected a bind, got unassigned"),
    }
}

/// T2 threshold policy: evidence below θ stays unassigned, evidence above
/// θ binds.
#[test]
fn threshold_policy_separates_binding_from_unassigned() {
    let repos = repos();
    let ctx = MatchContext::new(&repos, none());
    // A generic name without path evidence: below θ, unassigned.
    let weak = tab("https://chat.example.com/c/1", "fix cli bug", "");
    assert_eq!(match_tab_v2(&weak, &ctx), MatchDecision::Unassigned);
    // The same name with path-leaf evidence: above θ, bound.
    let strong = tab("https://chat.example.com/c/2", "t", "open /repos/cli");
    assert_eq!(bind_repo(match_tab_v2(&strong, &ctx)), "cli");
}

/// A1: symmetric evidence between two candidates is surfaced as
/// ambiguous, never guessed by a length tie-break.
#[test]
fn symmetric_evidence_surfaces_ambiguity() {
    let repos = repos();
    let ctx = MatchContext::new(&repos, none());
    let t = tab(
        "https://chat.example.com/c/1",
        "guiwright (oxide-core port)",
        "",
    );
    let decision = match_tab_v2(&t, &ctx);
    let MatchDecision::Ambiguous(candidates) = decision else {
        panic!("expected an ambiguous surface, got {decision:?}");
    };
    let names: Vec<&str> = candidates.iter().map(|c| c.repo.as_str()).collect();
    assert!(names.contains(&"guiwright") && names.contains(&"oxide-core"));
}

/// T1: the explicit user binding is the strongest signal and wins over
/// haystack evidence (the M70 corrections layer plugs in here).
#[test]
fn user_binding_beats_the_haystack() {
    let repos = repos();
    let ctx = MatchContext {
        user_binding: Some("oxide-core"),
        ..MatchContext::new(&repos, none())
    };
    let t = tab("https://chat.example.com/c/1", "review guiwright diff", "");
    let decision = match_tab_v2(&t, &ctx);
    assert_eq!(bind_repo(decision.clone()), "oxide-core");
    let MatchDecision::Bind(outcome) = decision else {
        unreachable!("bind_repo returned");
    };
    assert!(outcome.reasons.iter().any(|r| r.contains("user pinned")));
    // The runner-up evidence is surfaced as an alternative (A2).
    assert!(
        outcome
            .alternatives
            .iter()
            .any(|alt| alt.repo == "guiwright")
    );
    // A binding naming an unknown repo is ignored, not invented — the
    // haystack path decides instead (here: the title hit binds guiwright).
    let ctx_unknown = MatchContext {
        user_binding: Some("no-such-repo"),
        ..MatchContext::new(&repos, none())
    };
    let unknown_decision = match_tab_v2(&t, &ctx_unknown);
    assert_eq!(bind_repo(unknown_decision), "guiwright");
}

/// T1: recency of repo activity is a bump with a half-life decay, never
/// sole evidence — fresh activity pushes a just-below-θ candidate over
/// the threshold, stale activity does not.
#[test]
fn recency_bump_decays_with_a_half_life() {
    // `stats` (5 chars, no specificity tier) scores 0.5 on a title hit —
    // below θ, so the decay bump is the only thing that can carry it over.
    let repos = vec![("stats".to_string(), PathBuf::from("/repos/stats"))];
    let t = tab("https://chat.example.com/c/1", "stats UI polish", "");
    let now = 1_760_000_000_000_u64;

    // Fresh activity (1 hour ago): the bump carries the title hit over θ.
    let fresh = RepoRecency {
        now_ms: now,
        last_activity_ms: [(("stats".into()), now - 3_600_000)].into_iter().collect(),
    };
    let ctx = MatchContext::new(&repos, none()).recency(&fresh);
    assert_eq!(bind_repo(match_tab_v2(&t, &ctx)), "stats");

    // Stale activity (20 days ago): the bump decayed to nothing.
    let stale = RepoRecency {
        now_ms: now,
        last_activity_ms: [(("stats".into()), now - 20 * 24 * 3_600_000)]
            .into_iter()
            .collect(),
    };
    let ctx = MatchContext::new(&repos, none()).recency(&stale);
    assert_eq!(match_tab_v2(&t, &ctx), MatchDecision::Unassigned);

    // Recency alone (no other evidence) never binds.
    let silent = tab("https://chat.example.com/c/2", "unrelated chatter", "");
    assert_eq!(match_tab_v2(&silent, &ctx), MatchDecision::Unassigned);
}

/// T1: branch mentions bind specific names; generic names need more than
/// a branch token (H-061).
#[test]
fn branch_mentions_bind_specific_names_only() {
    let repos = repos();
    let ctx = MatchContext::new(&repos, none());
    let specific = with_branch(
        tab("https://chat.example.com/c/1", "t", ""),
        "feature/notes-app-server-auth",
    );
    assert_eq!(bind_repo(match_tab_v2(&specific, &ctx)), "notes-app-server");
    let generic = with_branch(tab("https://chat.example.com/c/2", "t", ""), "release/cli");
    assert_eq!(match_tab_v2(&generic, &ctx), MatchDecision::Unassigned);
}

/// T1: remote `owner/repo` mentions (the `acme/name` shape) bind by the
/// repository leaf.
#[test]
fn owner_repo_mentions_bind() {
    let repos = repos();
    let ctx = MatchContext::new(&repos, none());
    let t = tab(
        "https://chat.example.com/c/1",
        "standup notes",
        "acme/notes-app-server CI failed on main",
    );
    assert_eq!(bind_repo(match_tab_v2(&t, &ctx)), "notes-app-server");
}

/// T1: package/crate names from the intel map bind their repository.
#[test]
fn package_intel_binds_its_repository() {
    let repos = repos();
    let intel = RepoIntel {
        packages: [("oxide-core".to_string(), vec!["oxide_core".to_string()])]
            .into_iter()
            .collect(),
    };
    let ctx = MatchContext::new(&repos, none()).intel(&intel);
    let t = tab(
        "https://chat.example.com/c/1",
        "t",
        "published oxide_core to the registry",
    );
    assert_eq!(bind_repo(match_tab_v2(&t, &ctx)), "oxide-core");
}

/// The M43 decisive task hints ride through the v2 engine unchanged:
/// the hint's owner/repo leaf wins outright, an unknown leaf invents
/// nothing, and the longest same-leaf name wins.
#[test]
fn task_hints_stay_decisive_through_v2() {
    let repos = repos();
    let ctx = MatchContext::new(&repos, none());
    let t = with_task(
        tab(
            "https://jules.example.com/task/42",
            "Unrelated task title",
            "",
        ),
        "acme/guiwright",
    );
    assert_eq!(bind_repo(match_tab_v2(&t, &ctx)), "guiwright");

    let unknown = with_task(
        tab(
            "https://jules.example.com/task/42",
            "Unrelated task title",
            "",
        ),
        "acme/unknown-repo",
    );
    assert_eq!(match_tab_v2(&unknown, &ctx), MatchDecision::Unassigned);
}

/// A2: a bind outcome carries the reasons and the runner-up alternatives,
/// both strongest-first.
#[test]
fn bind_outcome_carries_reasons_and_alternatives() {
    let repos = repos();
    let ctx = MatchContext::new(&repos, none());
    let t = tab(
        "https://chat.example.com/c/1",
        "review notes-app-server",
        "Path: /repos/notes-app-server",
    );
    let decision = match_tab_v2(&t, &ctx);
    let MatchDecision::Bind(outcome) = decision else {
        panic!("expected a bind");
    };
    assert_eq!(outcome.repo, "notes-app-server");
    assert!(outcome.reasons.iter().any(|r| r.contains("path mentions")));
    assert!((0.0..=0.99).contains(&outcome.confidence));
}

/// H-061: opener inheritance is window-scoped in the v2 engine too.
#[test]
fn opener_inheritance_is_window_scoped_v2() {
    let repos = repos();
    let mut inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    inherited.insert(("chrome".to_string(), 11, 5), "guiwright".to_string());
    let ctx = MatchContext::new(&repos, &inherited);

    let mut child = tab("https://x.example.com/c/1", "unrelated", "");
    child.opener_tab_id = Some(5);
    child.window_id = 11;
    assert_eq!(bind_repo(match_tab_v2(&child, &ctx)), "guiwright");

    child.window_id = 12;
    assert_eq!(match_tab_v2(&child, &ctx), MatchDecision::Unassigned);
}

/// M80 T3 (`docs/milestones/M80.md`: "Use issues as matching signals
/// (M69)"): the ticket key in the checked-out branch names its repository
/// through the M69 package intel — a branch `feat/ABC-123-x` corroborates
/// the repo whose package `ABC` is.
#[test]
fn issue_keys_name_their_repository() {
    let repos = vec![(
        "shopmonorepo".to_string(),
        PathBuf::from("/repos/shopmonorepo"),
    )];
    let intel = RepoIntel {
        packages: [(
            "shopmonorepo".to_string(),
            vec!["checkout-service".to_string(), "abc".to_string()],
        )]
        .into_iter()
        .collect(),
    };
    let ctx = MatchContext::new(&repos, none()).intel(&intel);
    let t = with_branch(
        tab("https://chat.example.com/c/1", "t", "abc checkout work"),
        "feat/ABC-123-x",
    );
    let decision = match_tab_v2(&t, &ctx);
    assert_eq!(bind_repo(decision), "shopmonorepo");
}

/// M80 T3: the signal's reason names the key — the "Why is this here?"
/// explanation carries the issue reference (A2 shape).
#[test]
fn issue_key_signal_reports_its_reason() {
    let repos = vec![(
        "shopmonorepo".to_string(),
        PathBuf::from("/repos/shopmonorepo"),
    )];
    let intel = RepoIntel {
        packages: [("shopmonorepo".to_string(), vec!["abc".to_string()])]
            .into_iter()
            .collect(),
    };
    let ctx = MatchContext::new(&repos, none()).intel(&intel);
    let t = with_branch(
        tab("https://chat.example.com/c/1", "t", "abc checkout work"),
        "feat/ABC-123-x",
    );
    let MatchDecision::Bind(outcome) = match_tab_v2(&t, &ctx) else {
        panic!("expected a bind");
    };
    assert!(
        outcome
            .reasons
            .iter()
            .any(|reason| reason.contains("issue key ABC-123")),
        "the issue-key reason must ride the explanation: {:?}",
        outcome.reasons
    );
}

/// The issue-key signal is corroborating evidence only: a key naming no
/// candidate never binds on its own (the recency convention — never sole
/// evidence).
#[test]
fn issue_key_signal_is_never_sole_evidence() {
    let repos = vec![(
        "shopmonorepo".to_string(),
        PathBuf::from("/repos/shopmonorepo"),
    )];
    let intel = RepoIntel {
        packages: [("shopmonorepo".to_string(), vec!["abc".to_string()])]
            .into_iter()
            .collect(),
    };
    let ctx = MatchContext::new(&repos, none()).intel(&intel);
    let t = with_branch(
        tab("https://chat.example.com/c/1", "totally unrelated", ""),
        "feat/ABC-123-x",
    );
    assert_eq!(
        match_tab_v2(&t, &ctx),
        MatchDecision::Unassigned,
        "a key prefix alone stays below θ"
    );
}
