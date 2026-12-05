//! M25 T1 fuzz target — VS Code `storage.json` parser (INV-11): arbitrary
//! documents parse totally, and every returned window stays strictly inside
//! the repos root.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let root = std::path::Path::new("/repos");
    for path in braid_platform::workspace_parse::opened_windows_from_storage_json(text, root) {
        assert!(path.starts_with(root), "{path:?} escaped the repos root");
        assert!(path != root, "the root itself is not a workspace");
    }
});
