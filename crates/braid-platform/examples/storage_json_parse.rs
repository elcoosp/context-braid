//! M25 example (`docs/milestones/M25.md`): the platform-independent VS Code
//! `storage.json` parser seam. Feed it a document the way the macOS scanner
//! does — or fuzz it, or property-test it on any OS — and it returns the
//! workspace folders that are local directories strictly inside the repos
//! root. Run with `cargo run -p braid-platform --example storage_json_parse`.

use braid_platform::workspace_parse::{decode_file_uri_path, opened_windows_from_storage_json};

fn main() {
    // A storage.json in the shape VS Code writes: plain, remote, encoded
    // and outside-root folders, plus junk the parser must survive.
    let raw = serde_json::json!({
        "windowsState": {
            "openedWindows": [
                {"folder": "file:///repos/oxide-core"},
                {"folder": "file:///repos/braid%20lab"},
                {"folder": "file:///vscode-remote/ssh-remote%2Bhost/repos/remote"},
                {"folder": "file:///elsewhere/outside"},
                {"folder": "https://example.com/not-a-file"},
                {"broken": true}
            ]
        },
        "unrelated": {"junk": 42}
    });

    let root = std::path::Path::new("/repos");
    let windows = opened_windows_from_storage_json(&raw.to_string(), root);
    println!("document:\n{raw:#}");
    println!("\nworkspaces inside {root:?}: {windows:?}");

    // The percent-decoder seam (M0 H-041) behind the folder parsing.
    println!(
        "decode: {} -> {}",
        "/repos/braid%20lab",
        decode_file_uri_path("/repos/braid%20lab")
    );
}
