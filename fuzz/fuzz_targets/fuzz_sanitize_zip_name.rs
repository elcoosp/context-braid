//! M25 T1 fuzz target — Drop Inbox archive-name sanitizer (INV-11): an
//! arbitrary remote asset name reduces to a bare, non-dot, `.zip`-suffixed
//! file name or nothing — never a path component, never a panic.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(clean) = braid_daemon::drop_inbox::sanitize_zip_name(text) {
        assert!(!clean.is_empty() && !clean.starts_with('.'));
        assert!(!clean.contains('/'), "path separator survived: {clean:?}");
        assert!(clean.to_ascii_lowercase().ends_with(".zip"));
    }
});
