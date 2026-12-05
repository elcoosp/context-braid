//! M25 T1 fuzz target — remote-URL normalizer: arbitrary remotes normalize
//! to empty or a GitHub-hosted HTTPS URL, never a panic.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let normalized = braid_git::remote_to_github_url(text);
    debug_assert!(
        normalized.is_empty() || normalized.starts_with("https://github.com"),
        "normalizer left the GitHub host: {text:?} -> {normalized:?}"
    );
});
