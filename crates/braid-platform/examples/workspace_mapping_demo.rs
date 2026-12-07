//! M62 example (`docs/milestones/M62.md`): the full VS Code-family workspace
//! mapping seam. Feed it a `storage.json` document the way the discovery
//! engine does — plain folders, percent-encoded names, multi-root
//! `.code-workspace` bundles and `vscode-remote` sessions — and it returns
//! the local repositories strictly inside the repos root plus the typed
//! remote sessions. Run with
//! `cargo run -p braid-platform --example workspace_mapping_demo`.

use braid_platform::workspace_parse::{WorkspaceFileCache, workspace_mapping_from_value};
use std::path::Path;

fn main() {
    // A storage.json in the shape VS Code writes: a percent-encoded local
    // folder, a multi-root workspace bundle, remote ssh/dev-container/WSL
    // authorities, an outside-root folder and junk the parser must survive.
    let raw = serde_json::json!({
        "windowsState": {
            "openedWindows": [
                {"folder": "file:///repos/braid%20lab"},
                {"workspaceIdentifier": "file:///repos/mono.code-workspace"},
                {"folder": "vscode-remote://ssh-remote%2Bdev.example.com/home/me/proj"},
                {"folder": "vscode-remote://dev-container%2Bb342.../workspaces/api"},
                {"folder": "vscode-remote://wsl%2BUbuntu-22.04/home/me/code"},
                {"folder": "file:///elsewhere/outside"},
                {"broken": true}
            ],
            "lastActiveWindow": {"folder": "file:///repos/braid%20lab"}
        }
    });

    let root = Path::new("/repos");
    let mapping = workspace_mapping_from_value(&raw, root);
    println!("document:\n{raw:#}");
    println!(
        "\nlocal repos inside {}: {:?}",
        root.display(),
        mapping.local
    );
    for session in &mapping.remote {
        println!(
            "remote session: kind={} host={} path={}",
            session.kind.authority(),
            session.host,
            session.path
        );
    }

    // The A3 mtime cache: a second refresh of the same file re-parses
    // nothing. (Here the file does not exist, so both rounds yield the
    // default mapping — the demo shows the seam, the bench pins the cost.)
    let mut cache = WorkspaceFileCache::new();
    let cached = cache.mapping_for(Path::new("/repos/User/globalStorage/storage.json"), root);
    println!("\ncached refresh (missing file, last-good): {cached:?}");
}
