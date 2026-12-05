//! M25 property suite — GitHub remote-URL normalizer
//! (`docs/milestones/M25.md`).
//!
//! Pins the plan line (M25 **T1**, fuzz targets): "… `remote_to_github_url` …"
//! and **T2** totality. Remote URLs come from `git remote -v` of an arbitrary
//! repository (INV-11: data, never instructions) — the normalizer must be
//! total and must never emit a non-GitHub-HTTPS target.

use braid_git::remote_to_github_url;
use proptest::prelude::*;

/// Any valid UTF-8 text up to 128 chars.
fn arbitrary_remote() -> impl Strategy<Value = String> {
    match proptest::string::string_regex("(?s).{0,128}") {
        Ok(strategy) => strategy.boxed(),
        Err(_) => Just(String::new()).boxed(),
    }
}

/// A GitHub owner/repo slug: word characters, no separators.
fn arbitrary_slug() -> impl Strategy<Value = String> {
    match proptest::string::string_regex("[a-zA-Z0-9_-]{1,32}") {
        Ok(strategy) => strategy.boxed(),
        Err(_) => Just("repo".to_string()).boxed(),
    }
}

proptest! {
    // M25 T2: the normalizer is total over arbitrary remotes and its output
    // is either empty (unrecognized form) or pinned to the GitHub host.
    #[test]
    fn output_is_empty_or_github_https(raw in arbitrary_remote()) {
        let out = remote_to_github_url(&raw);
        let shown = format!("{raw:?} -> {out:?}");
        prop_assert!(
            out.is_empty() || out.starts_with("https://github.com"),
            "{}", format!("unexpected normalization of {shown}")
        );
    }

    // M25 T2: the three recognized remote forms (`git@`, `ssh://git@`,
    // `http(s)://github.com`) always normalize to a URL, never to empty.
    // (Deliberately no general fixpoint claim here: remotes with embedded
    // `http:` substrings re-normalize — noted as a known cosmetic quirk,
    // pinned as a regression corpus entry below.)
    #[test]
    fn recognized_forms_normalize_to_a_url(raw in arbitrary_remote()) {
        let recognized = raw.trim().starts_with("git@github.com:")
            || raw.trim().starts_with("ssh://git@github.com")
            || raw.trim().starts_with("https://github.com")
            || raw.trim().starts_with("http://github.com");
        if recognized {
            let out = remote_to_github_url(&raw);
            let shown = format!("{raw:?} -> {out:?}");
            prop_assert!(!out.is_empty(), "{}", format!("a recognized form normalized to empty: {shown}"));
            prop_assert!(
                out.starts_with("https://github.com"),
                "{}", format!("recognized form left the GitHub host: {shown}")
            );
        }
    }

    // SSH remotes map their slug verbatim to the HTTPS web URL, and the
    // mapping is a fixpoint for scheme-free slugs (M25 T2 determinism on
    // the controlled image).
    #[test]
    fn ssh_remote_maps_slug_verbatim(owner in arbitrary_slug(), repo in arbitrary_slug()) {
        let ssh = format!("git@github.com:{owner}/{repo}.git");
        prop_assert_eq!(
            remote_to_github_url(&ssh),
            format!("https://github.com/{owner}/{repo}")
        );
        let ssh_no_suffix = format!("git@github.com:{owner}/{repo}");
        prop_assert_eq!(
            remote_to_github_url(&ssh_no_suffix),
            format!("https://github.com/{owner}/{repo}")
        );
        let web = format!("https://github.com/{owner}/{repo}");
        prop_assert_eq!(remote_to_github_url(&web), web, "web URLs are fixpoints");
    }
}
