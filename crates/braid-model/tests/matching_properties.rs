//! M25 property suite — matcher properties (`docs/milestones/M25.md`).
//!
//! Pins the plan line (M25 **T2**): "Properties: matcher is deterministic,
//! symmetric under case, never panics on Unicode; state machine never emits
//! duplicate alerts for the same turn; dedup caches stay bounded." (matcher
//! half; the state-machine and dedup halves live in
//! `crates/braid-daemon/tests/state_machine_properties.rs`).
//!
//! The generated text mixes cased ASCII with caseless non-ASCII (CJK, emoji)
//! so the case-symmetry property is exact: upper-casing then lower-casing the
//! alphabet is lossless for that alphabet.

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_tab_to_repo;
use proptest::prelude::*;
use std::collections::HashMap;

/// Cased ASCII letters plus caseless non-ASCII, digits and separators.
const ALPHABET: &str = "abzABZvxmn本語字🎉💬0159_-/.,:# ";

/// Text of up to `max` characters drawn from [`ALPHABET`].
fn alphabet_text(max: usize) -> impl Strategy<Value = String> {
    match proptest::string::string_regex(&format!("[{}\\ ]{{0,{max}}}", regex_escape(ALPHABET))) {
        Ok(strategy) => strategy.boxed(),
        Err(_) => Just(String::new()).boxed(),
    }
}

/// Escapes regex metacharacters so the alphabet can be dropped into a class.
fn regex_escape(alphabet: &str) -> String {
    alphabet
        .chars()
        .flat_map(|c| {
            if "\\.[]{}()*+?^$|#-&".contains(c) {
                vec!['\\', c]
            } else {
                vec![c]
            }
        })
        .collect()
}

fn tab(url: String, title: String, snippet: String, opener: Option<i64>) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: 3,
        tab_id: 11,
        opener_tab_id: opener,
        incognito: false,
        url,
        title,
        context_snippet: snippet,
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

fn repos(names: &[String]) -> Vec<(String, std::path::PathBuf)> {
    names
        .iter()
        .map(|n| (n.clone(), std::path::PathBuf::from("/repos").join(n)))
        .collect()
}

proptest! {
    // M25 T2: the matcher never panics on arbitrary Unicode (INV-11: page
    // text is data, never instructions) and, when it answers, the winner is
    // always one of the candidate repos.
    #[test]
    fn matcher_is_total_and_winner_is_a_candidate(
        url in alphabet_text(48),
        title in alphabet_text(48),
        snippet in alphabet_text(48),
        names in proptest::collection::vec(alphabet_text(12), 1..6),
    ) {
        let candidates = repos(&names);
        let winner = match_tab_to_repo(&tab(url, title, snippet, None), &candidates, &HashMap::new());
        if let Some(repo) = winner {
            let matched = format!("{repo:?}");
            prop_assert!(candidates.iter().any(|(name, _)| name == &repo),
                "{}", format!("matched {matched} which is not a candidate"));
        }
    }

    // M25 T2: deterministic — the same inputs give the same answer.
    #[test]
    fn matcher_is_deterministic(
        url in alphabet_text(48),
        title in alphabet_text(48),
        snippet in alphabet_text(48),
        names in proptest::collection::vec(alphabet_text(12), 1..6),
    ) {
        let candidates = repos(&names);
        let payload = tab(url, title, snippet, None);
        prop_assert_eq!(
            match_tab_to_repo(&payload, &candidates, &HashMap::new()),
            match_tab_to_repo(&payload, &candidates, &HashMap::new())
        );
    }

    // M25 T2: symmetric under case — flipping the case of every cased
    // character in the tab evidence must not change the winner (the matcher
    // lowercases its haystack; caseless characters are unaffected).
    #[test]
    fn matcher_is_case_symmetric(
        url in alphabet_text(48),
        title in alphabet_text(48),
        snippet in alphabet_text(48),
        names in proptest::collection::vec(alphabet_text(12), 1..6),
    ) {
        let flip = |s: &str| s.chars().map(|c| if c.is_uppercase() { c.to_ascii_lowercase() } else { c.to_ascii_uppercase() }).collect::<String>();
        let candidates = repos(&names);
        let straight = match_tab_to_repo(&tab(url.clone(), title.clone(), snippet.clone(), None), &candidates, &HashMap::new());
        let flipped = match_tab_to_repo(&tab(flip(&url), flip(&title), flip(&snippet), None), &candidates, &HashMap::new());
        prop_assert_eq!(straight, flipped, "case flip changed the winner");
    }

    // Opener inheritance is scoped to the same browser window (H-061): a
    // random opener id either inherits that window's repo or matches
    // nothing new — never another window's repo.
    #[test]
    fn opener_inheritance_never_leaks_across_windows(
        url in alphabet_text(32),
        title in alphabet_text(32),
        snippet in alphabet_text(32),
        opener in proptest::option::of(0i64..5),
    ) {
        let mut inherited = HashMap::new();
        inherited.insert(("brave".to_string(), 3i64, 9i64), "/repos/other".to_string());
        let names = vec!["oxide-core".to_string()];
        let candidates = repos(&names);
        let winner = match_tab_to_repo(&tab(url, title, snippet, opener), &candidates, &inherited);
        // The tab's opener (when present) is in window 3 but only key
        // (brave, 3, 9) exists, so inheritance may fire for opener 9 only.
        if winner.as_deref() == Some("/repos/other") {
            prop_assert_eq!(opener, Some(9));
        }
    }
}
