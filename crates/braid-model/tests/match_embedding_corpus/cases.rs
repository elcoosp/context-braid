//! The M190 evaluation corpus (`docs/milestones/M190.md` T2): labeled
//! cases where the lexical signals are thin — conversations that
//! *describe a project's purpose instead of its name* (the "Why this
//! matters" line) — plus precision-guard cases whose lexical binds must
//! not move. Labels are assigned by construction and the gate runs
//! unchanged over it.
//!
//! Three kinds:
//! - [`Kind::WeakLexical`] — a single sub-θ snippet mention of the
//!   repository name (0.40 + the 0.15 specificity bonus = 0.55 < θ): the
//!   baseline leaves it unassigned; the embedding bump lifts the true
//!   repo across θ (the recall-improvement mechanism).
//! - [`Kind::PurposeOnly`] — no lexical hit at all: the embedding channel
//!   must never bind alone (the weak-signal posture, T1).
//! - [`Kind::LexicalBind`] — strong lexical binds that must not move when
//!   the channel is enabled (the equal-precision guard).
//!
//! The repository names are non-hyphenated and ≥ 7 characters so a single
//! word channel lands strictly below the bind threshold θ (the hyphen
//! specificity bonus is +0.20, which would push even a snippet hit to
//! 0.60).

use braid_model::domain::{AgentStatus, TabContextPayload};

/// The expected decision for a corpus case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    /// The engine must bind exactly this repository once the embedding
    /// channel is enabled.
    Bind(String),
    /// The engine must never bind this case: embedding-only evidence
    /// surfaces, never guesses (T1 weak-signal posture).
    NotBound(String),
    /// The bind is lexical and must not change when the channel is on.
    Unchanged(String),
}

/// What evidence the case carries (drives the expectation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Sub-θ lexical evidence only (the recall mechanism).
    WeakLexical,
    /// Purpose-description evidence only (never bound).
    PurposeOnly,
    /// Strong lexical evidence (the precision guard).
    LexicalBind,
}

/// One labeled corpus case.
#[derive(Debug, Clone)]
pub struct Case {
    pub id: String,
    pub kind: Kind,
    pub expected: Expected,
    pub tab: TabContextPayload,
}

/// The corpus repositories: `(name, path, vocabulary text)`. The
/// vocabulary stands in for the README/package/commit text the daemon
/// folds (T1: "per-repo vocabulary embeddings").
pub fn repos() -> Vec<(String, std::path::PathBuf, String)> {
    vec![
        (
            "invoices".to_string(),
            std::path::PathBuf::from("/Users/dev/repos/invoices"),
            "invoice billing ledger payments reconciliation vat tax currency invoicing \
             customer statements pdf export api service"
                .to_string(),
        ),
        (
            "trailmaps".to_string(),
            std::path::PathBuf::from("/Users/dev/repos/trailmaps"),
            "hiking trails gps waypoints elevation offline maps routing topo terrain \
             geojson tile server outdoor navigation"
                .to_string(),
        ),
        (
            "sentinels".to_string(),
            std::path::PathBuf::from("/Users/dev/repos/sentinels"),
            "secrets scanning entropy detection credential leak prevention audit \
             baseline security policy compliance scanner"
                .to_string(),
        ),
        (
            "timesheets".to_string(),
            std::path::PathBuf::from("/Users/dev/repos/timesheets"),
            "timesheet hours tracking payroll overtime project billing worklog reports \
             spreadsheet export weekly summary"
                .to_string(),
        ),
        (
            "relaypulse".to_string(),
            std::path::PathBuf::from("/Users/dev/repos/relaypulse"),
            "websocket relay streaming realtime pubsub heartbeat reconnect backpressure \
             fanout messaging gateway server"
                .to_string(),
        ),
        (
            "lexiconsearch".to_string(),
            std::path::PathBuf::from("/Users/dev/repos/lexiconsearch"),
            "fulltext search indexing tokenizer ranking lexical fuzzymatch dictionary \
             spellcheck corpus query engine"
                .to_string(),
        ),
    ]
}

/// The per-repo package names the daemon feeds through the M69 intel map.
pub fn repo_intel() -> braid_model::match_v2::RepoIntel {
    let mut intel = braid_model::match_v2::RepoIntel::default();
    for (name, _, vocab) in repos() {
        // Derive a package name from the vocabulary's first two tokens —
        // deterministic per repo, distinct across repos.
        let pkg: String = vocab
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join("-");
        intel.packages.insert(name, vec![pkg]);
    }
    intel
}

fn tab(id: usize, title: &str, snippet: &str, url: &str) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".to_string(),
        window_id: 1,
        tab_id: i64::try_from(id).unwrap_or(0),
        opener_tab_id: None,
        incognito: false,
        url: url.to_string(),
        title: title.to_string(),
        context_snippet: snippet.to_string(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// The corpus cases (labeled by construction).
pub fn corpus() -> Vec<Case> {
    let repos = repos();
    let mut cases = Vec::new();
    let mut id = 0usize;
    let mut next_id = || {
        id += 1;
        id
    };

    // Weak-lexical cases: exactly one snippet mention of the repository
    // name in topic context (0.40 + 0.15 bonus = 0.55 < θ). The title and
    // URL are generic — no other channel fires at baseline. The embedding
    // bump lifts the true repo across θ; the other repos have zero
    // lexical confidence and only a sub-floor cross-similarity.
    let weak: &[(&str, usize, &str)] = &[
        (
            "weak-invoices",
            0,
            "we should extend invoices for payments ledger reconciliation work",
        ),
        (
            "weak-trailmaps",
            1,
            "the trailmaps elevation waypoints geojson tiles need routing",
        ),
        (
            "weak-sentinels",
            2,
            "sentinels entropy credential scanning prevention audit found gaps",
        ),
        (
            "weak-timesheets",
            3,
            "timesheets payroll overtime worklog spreadsheet export weekly",
        ),
        (
            "weak-relaypulse",
            4,
            "relaypulse heartbeat reconnect backpressure fanout messaging gateway",
        ),
        (
            "weak-lexiconsearch",
            5,
            "lexiconsearch tokenizer ranking fuzzymatch dictionary spellcheck corpus",
        ),
    ];
    for (name, repo_idx, snippet) in weak {
        let (repo_name, _, _) = &repos[*repo_idx];
        cases.push(Case {
            id: (*name).to_string(),
            kind: Kind::WeakLexical,
            expected: Expected::Bind(repo_name.clone()),
            tab: tab(
                next_id(),
                "planning discussion",
                snippet,
                &format!("https://chat.example.com/c/thread-{}", next_id()),
            ),
        });
    }

    // Purpose-only cases: the conversation describes what the project is
    // for, never its name or package. The engine must never bind on the
    // embedding channel alone (T1 weak-signal posture: surfaced, not
    // guessed).
    let purpose: &[(&str, usize, &str)] = &[
        (
            "purpose-invoices",
            0,
            "we need to reconcile customer payments and vat statements every month",
        ),
        (
            "purpose-trailmaps",
            1,
            "planning a route with elevation and offline maps for hiking",
        ),
        (
            "purpose-sentinels",
            2,
            "scan the repo for credential leaks before the audit",
        ),
        (
            "purpose-timesheets",
            3,
            "track project hours and overtime for the weekly payroll report",
        ),
        (
            "purpose-relaypulse",
            4,
            "stream heartbeat events to clients with reconnect backpressure",
        ),
        (
            "purpose-lexiconsearch",
            5,
            "index the corpus and rank queries with a fuzzy tokenizer",
        ),
    ];
    for (name, repo_idx, snippet) in purpose {
        let (repo_name, _, _) = &repos[*repo_idx];
        cases.push(Case {
            id: (*name).to_string(),
            kind: Kind::PurposeOnly,
            expected: Expected::NotBound(repo_name.clone()),
            tab: tab(
                next_id(),
                "architecture discussion",
                snippet,
                "https://chat.example.com/c/design-notes",
            ),
        });
    }

    // Lexical-bind guards: strong evidence binds lexically today and must
    // bind identically with the embedding channel enabled.
    let lexical: &[(&str, usize, &str, &str)] = &[
        (
            "bind-invoices",
            0,
            "Working on invoices",
            "path /Users/dev/repos/invoices reviewed",
        ),
        (
            "bind-trailmaps",
            1,
            "trailmaps tiles",
            "the trailmaps geojson cache",
        ),
        (
            "bind-sentinels",
            2,
            "sentinels findings",
            "sentinels audit output attached",
        ),
        (
            "bind-timesheets",
            3,
            "timesheets export",
            "timesheets payroll spreadsheet",
        ),
        (
            "bind-relaypulse",
            4,
            "relaypulse reconnect",
            "relaypulse gateway fanout",
        ),
        (
            "bind-lexiconsearch",
            5,
            "lexiconsearch tokenizer",
            "lexiconsearch spellcheck corpus",
        ),
    ];
    for (name, repo_idx, title, snippet) in lexical {
        let (repo_name, _, _) = &repos[*repo_idx];
        cases.push(Case {
            id: (*name).to_string(),
            kind: Kind::LexicalBind,
            expected: Expected::Unchanged(repo_name.clone()),
            tab: tab(
                next_id(),
                title,
                snippet,
                &format!("https://chat.example.com/c/{}", next_id()),
            ),
        });
    }

    cases
}

/// The M190 corpus size gate: enough labeled cases for a meaningful
/// recall delta (T2 "Evaluate on the labeled corpus").
#[test]
fn corpus_is_large_enough() {
    let total = corpus().len();
    assert!(
        total >= 18,
        "M190 corpus needs >= 18 labeled cases, got {total}"
    );
}
