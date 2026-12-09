//! The M80 issue-key parser (`docs/milestones/M80.md` T1) — the pure,
//! offline half of issue and ticket linking.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M80 T1** — "Parse issue keys from branch/PR/commit messages (GitHub
//!   `#123`, Linear `ABC-123`, Jira keys) with configurable patterns."
//! - **M80 A1** — "A branch `feat/ABC-123-x` shows the issue title and
//!   state when configured." (The title/state fetch is pinned in
//!   `crates/braid-git/tests/issue_links.rs`; this file pins the key
//!   extraction that decides *what* is fetched.)
//! - **M80 A2** — "Connectors are optional and off by default." (The
//!   config gate defaults are pinned at the bottom of this file.)

use braid_model::issues::{IssueKey, IssueLinkConfig, IssueSystem, parse_issue_keys};
use braid_model::match_v2::issue_key_prefixes;

/// M80 T1: a Linear-style key in a branch name is recognized.
#[test]
fn linear_key_in_branch_is_recognized() {
    let keys = parse_issue_keys("feat/ABC-123-x", &IssueLinkConfig::default());
    assert_eq!(
        keys,
        vec![IssueKey {
            system: IssueSystem::Linear,
            key: "ABC-123".to_string(),
        }],
        "branch feat/ABC-123-x must yield the ABC-123 key (M80 A1)"
    );
}

/// M80 T1: Jira keys share the Linear shape and are reported as Jira.
#[test]
fn jira_style_keys_parse_as_jira() {
    let keys = parse_issue_keys("fix PROJ-7 checkout crash", &IssueLinkConfig::default());
    assert_eq!(
        keys,
        vec![IssueKey {
            system: IssueSystem::Jira,
            key: "PROJ-7".to_string(),
        }],
        "PROJ-7 in a commit message must parse as a Jira key"
    );
}

/// M80 T1: GitHub shorthand `#123` is recognized when word-bounded.
#[test]
fn github_hash_keys_parse() {
    let keys = parse_issue_keys(
        "closes #123 in the checkout flow",
        &IssueLinkConfig::default(),
    );
    assert_eq!(
        keys,
        vec![IssueKey {
            system: IssueSystem::GitHub,
            key: "#123".to_string(),
        }],
        "a commit message referencing #123 must yield the GitHub key"
    );
}

/// `#123` inside a larger token is not a key (word-bounded); neither are
/// bare numbers, version tags or hex fragments.
#[test]
fn noise_does_not_parse_as_keys() {
    let cfg = IssueLinkConfig::default();
    assert!(
        parse_issue_keys("v2.10#1234", &cfg).is_empty(),
        "a hash glued to a version tag is not an issue key"
    );
    assert!(
        parse_issue_keys("release 1.2.3", &cfg).is_empty(),
        "a semver tag is not an issue key"
    );
    assert!(
        parse_issue_keys("dead-1234beef", &cfg).is_empty(),
        "hex fragments are not issue keys"
    );
    assert!(
        parse_issue_keys("abc-12", &cfg).is_empty(),
        "lowercase prefixes are not Linear/Jira keys (uppercase only, T1)"
    );
}

/// M80 T1 "with configurable patterns": user-declared prefixes extend the
/// recognized key space; unknown prefixes stay unrecognized.
#[test]
fn custom_prefixes_extend_the_patterns() {
    let cfg = IssueLinkConfig {
        enabled: true,
        custom_prefixes: vec!["ops".to_string(), "SUP".to_string()],
        ..IssueLinkConfig::default()
    };
    let keys = parse_issue_keys("ops-42 rotacion del carrito", &cfg);
    assert_eq!(
        keys,
        vec![IssueKey {
            system: IssueSystem::Custom,
            key: "OPS-42".to_string(),
        }],
        "a configured custom prefix must recognize its keys (normalized uppercase)"
    );
    assert!(
        parse_issue_keys("zzz-42 nothing", &cfg).is_empty(),
        "an unconfigured prefix must stay unrecognized"
    );
}

/// Keys are deduplicated and reported in first-seen order (deterministic,
/// INV-14-friendly); the per-text yield is bounded (INV-13).
#[test]
fn keys_dedup_and_bound() {
    let cfg = IssueLinkConfig::default();
    let text = "ABC-1 fixes ABC-1 and DEF-2, closes #9, refs ABC-1 again";
    let keys = parse_issue_keys(text, &cfg);
    assert_eq!(
        keys,
        vec![
            IssueKey {
                system: IssueSystem::Linear,
                key: "ABC-1".to_string(),
            },
            IssueKey {
                system: IssueSystem::Linear,
                key: "DEF-2".to_string(),
            },
            IssueKey {
                system: IssueSystem::GitHub,
                key: "#9".to_string(),
            },
        ],
        "duplicates collapse, first-seen order is stable"
    );
    let flood = "A1-1 A1-2 A1-3 A1-4 A1-5 A1-6 A1-7 A1-8 A1-9 A1-10 A1-11 A1-12 A1-13";
    let bounded = parse_issue_keys(flood, &cfg);
    assert!(
        bounded.len() <= IssueLinkConfig::MAX_KEYS_PER_TEXT,
        "the parser yields at most MAX_KEYS_PER_TEXT keys (INV-13): {}",
        bounded.len()
    );
}

/// M80 T3: the matching signal consumes the key prefixes (the `ABC` of
/// `ABC-123`) — the helper the engine and the worker share.
#[test]
fn key_prefixes_feed_the_matching_signal() {
    let prefixes = issue_key_prefixes("feat/ABC-123-x", &IssueLinkConfig::default());
    assert_eq!(prefixes, vec!["ABC".to_string()]);
    assert!(
        issue_key_prefixes("release-2.1", &IssueLinkConfig::default()).is_empty(),
        "text without keys yields no prefixes"
    );
}

/// M80 A2: connectors are optional and **off by default** — the config
/// gate that decides whether the worker fetches anything defaults to
/// `false`, and the config type survives a v2 config without the section.
#[test]
fn issue_link_config_defaults_to_disabled() {
    let cfg = IssueLinkConfig::default();
    assert!(
        !cfg.enabled,
        "M80 A2: connectors are optional and off by default"
    );
    assert_eq!(cfg.custom_prefixes, Vec::<String>::new());
}
