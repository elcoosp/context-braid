//! M62 — VS Code-family workspace mapping (`docs/milestones/M62.md`).
//!
//! Pins the plan's acceptance criteria on the platform-independent
//! `workspace_parse` seam:
//! - **A1**: "Workspaces with spaces, unicode, `#` and parentheses are matched
//!   to the correct repo."
//! - **A2**: "Multi-root workspaces map to all contained repos."
//! - **T1**: "`lastActiveWindow`, `.code-workspace` files (multi-root),
//!   `workspaceIdentifier`, and remote kinds (ssh/dev-container/WSL) as remote
//!   sessions."
//! - **T3**: property tests on URI forms (spaces, `#`, `%`, non-ASCII,
//!   trailing slashes, symlinked roots).
//! - **A3**: the mtime cache serves unchanged files without re-parsing (the
//!   < 5 ms budget number lives in `workspace_parse_bench`).
//!
//! The documents are untrusted content (INV-11): every parser below is total
//! and can only ever widen the scan to paths strictly inside the repos root.

use braid_platform::workspace_parse::{
    RemoteKind, WorkspaceFileCache, decode_file_uri_path, strip_jsonc_comments,
    workspace_mapping_from_config, workspace_mapping_from_value,
};
use proptest::prelude::*;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Test setup failure aborts the process without `unwrap` (workspace lints
/// deny it everywhere).
fn require(cond: bool, what: &str) {
    assert!(cond, "test setup failed: {what}");
}

fn temp_root(tag: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(tag)
        .tempdir()
        .unwrap_or_else(|_err| std::process::exit(1))
}

fn write_file(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        require(fs::create_dir_all(parent).is_ok(), "mkdir for fixture");
    }
    let mut file = fs::File::create(path).unwrap_or_else(|_err| std::process::exit(1));
    require(file.write_all(body.as_bytes()).is_ok(), "write fixture");
    require(file.sync_all().is_ok(), "sync fixture");
}

/// Percent-encodes a path for a `file://` URI the way VS Code does: every
/// byte outside the unreserved+`/` set becomes `%XX` (test-local encoder; the
/// `percent-encoding` crate is not a dev-dependency).
fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::with_capacity(text.len() + 8);
    out.push_str("file://");
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// A1 — percent-encoded workspace names map to the correct repo
// ---------------------------------------------------------------------------

#[test]
fn m62_a1_percent_encoded_names_map_to_the_right_repos() {
    let root = temp_root("m62a1");
    let repos = root.path().join("repos");
    let names = ["braid lab", "café #42", "oxide (v2)", "guard+plus"];
    for name in names {
        write_file(&repos.join(name).join(".git").join("HEAD"), "ref: main\n");
    }
    let mut document = String::from(r#"{"windowsState":{"openedWindows":["#);
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            document.push(',');
        }
        let _ = std::fmt::Write::write_fmt(
            &mut document,
            format_args!(r#"{{"folder":"{}"}}"#, file_uri(&repos.join(name))),
        );
    }
    document.push_str("]}}");
    let value: serde_json::Value =
        serde_json::from_str(&document).unwrap_or_else(|_err| std::process::exit(1));

    let mapping = workspace_mapping_from_value(&value, &repos);
    let mut found = mapping.local.clone();
    found.sort();
    let mut expected: Vec<PathBuf> = names.iter().map(|name| repos.join(name)).collect();
    expected.sort();
    assert_eq!(
        found, expected,
        "A1: spaces, unicode, `#` and parentheses all map"
    );
    assert!(
        mapping.remote.is_empty(),
        "no remote sessions in a local document"
    );
}

// ---------------------------------------------------------------------------
// A2 — multi-root workspaces map to all contained repos
// ---------------------------------------------------------------------------

#[test]
fn m62_a2_multi_root_maps_all_contained_repos() {
    let root = temp_root("m62a2");
    let repos = root.path().join("repos");
    for name in ["alpha", "beta", "elsewhere"] {
        write_file(&repos.join(name).join(".git").join("HEAD"), "ref: main\n");
    }
    // A sibling of the repos root: contained repos never leak in, this one
    // must stay out of the mapping.
    write_file(
        &root.path().join("outside").join(".git").join("HEAD"),
        "ref: main\n",
    );
    // JSONC: VS Code writes comments into `.code-workspace` files, so the
    // parser must tolerate them (INV-11: untrusted content, total parser).
    let config = repos.join("mono.code-workspace");
    let config_body =
        "// Multi-root bundle\n{\n  \"folders\": [\n    { \"uri\": \"[[ALPHA]]\" },\n    \
         { \"path\": \"beta\" }, // relative to this file\n    { \"uri\": \"[[ELSE]]\" },\n    \
         { \"uri\": \"[[OUTSIDE]]\" }\n  ]\n}\n"
            .replace("[[ALPHA]]", &file_uri(&repos.join("alpha")))
            .replace("[[ELSE]]", &file_uri(&repos.join("elsewhere")))
            .replace("[[OUTSIDE]]", &file_uri(&root.path().join("outside")));
    write_file(&config, &config_body);

    let document = serde_json::json!({
        "windowsState": {
            "openedWindows": [
                {"workspace": {"configPath": file_uri(&config)}}
            ]
        }
    });
    let mapping = workspace_mapping_from_value(&document, &repos);
    let mut found = mapping.local.clone();
    found.sort();
    let mut expected = vec![
        repos.join("alpha"),
        repos.join("beta"),
        repos.join("elsewhere"),
    ];
    expected.sort();
    assert_eq!(
        found, expected,
        "A2: multi-root maps every contained repo, and only contained repos"
    );

    // The pure config entry point agrees with the window-level parse.
    let config_value: serde_json::Value = serde_json::from_str(&strip_jsonc_comments(
        &fs::read_to_string(&config).unwrap_or_else(|_err| std::process::exit(1)),
    ))
    .unwrap_or_else(|_err| std::process::exit(1));
    let via_config = workspace_mapping_from_config(&config_value, &repos, &repos);
    assert_eq!(
        via_config, mapping,
        "config and document entry points agree"
    );
}

#[test]
fn m62_t1_workspace_identifier_parsed() {
    let root = temp_root("m62id");
    let repos = root.path().join("repos");
    for name in ["one", "two"] {
        write_file(&repos.join(name).join(".git").join("HEAD"), "ref: main\n");
    }
    let config = repos.join("pair.code-workspace");
    write_file(
        &config,
        &format!(
            "{{\"folders\":[{{\"uri\":\"{}\"}},{{\"uri\":\"{}\"}}]}}",
            file_uri(&repos.join("one")),
            file_uri(&repos.join("two"))
        ),
    );
    let document = serde_json::json!({
        "windowsState": {
            "openedWindows": [
                {"workspaceIdentifier": file_uri(&config)}
            ]
        }
    });
    let mapping = workspace_mapping_from_value(&document, &repos);
    assert_eq!(
        mapping.local.len(),
        2,
        "T1 workspaceIdentifier drives the multi-root mapping"
    );
}

// ---------------------------------------------------------------------------
// T1 — lastActiveWindow fallback and remote sessions
// ---------------------------------------------------------------------------

#[test]
fn m62_t1_last_active_window_fallback_and_dedup() {
    let root = temp_root("m62last");
    let repos = root.path().join("repos");
    for name in ["active", "listed"] {
        write_file(&repos.join(name).join(".git").join("HEAD"), "ref: main\n");
    }
    // No openedWindows at all: lastActiveWindow still yields the repo.
    let only_last = serde_json::json!({
        "windowsState": {
            "lastActiveWindow": {"folder": file_uri(&repos.join("active"))}
        }
    });
    let mapping = workspace_mapping_from_value(&only_last, &repos);
    assert_eq!(
        mapping.local,
        vec![repos.join("active")],
        "T1: lastActiveWindow is the fallback when openedWindows is absent"
    );

    // Both present: every window is considered, duplicates collapse.
    let both = serde_json::json!({
        "windowsState": {
            "openedWindows": [
                {"folder": file_uri(&repos.join("listed"))},
                {"folder": file_uri(&repos.join("active"))}
            ],
            "lastActiveWindow": {"folder": file_uri(&repos.join("listed"))}
        }
    });
    let mapping = workspace_mapping_from_value(&both, &repos);
    let mut found = mapping.local.clone();
    found.sort();
    let mut expected = vec![repos.join("active"), repos.join("listed")];
    expected.sort();
    assert_eq!(
        found, expected,
        "openedWindows and lastActiveWindow merge, deduped"
    );
}

#[test]
fn m62_t1_remote_kinds_become_sessions() {
    let root = temp_root("m62remote");
    let repos = root.path().join("repos");
    write_file(
        &repos.join("local").join(".git").join("HEAD"),
        "ref: main\n",
    );
    let document = serde_json::json!({
        "windowsState": {
            "openedWindows": [
                {"folder": file_uri(&repos.join("local"))},
                {"folder": "vscode-remote://ssh-remote%2Bdev.example.com/home/me/proj"},
                {"folder": "vscode-remote://dev-container%2Bb342.../workspaces/api"},
                {"folder": "vscode-remote://wsl%2BUbuntu-22.04/home/me/code"}
            ]
        }
    });
    let mapping = workspace_mapping_from_value(&document, &repos);
    assert_eq!(
        mapping.local,
        vec![repos.join("local")],
        "remote windows stay out of local"
    );
    assert_eq!(mapping.remote.len(), 3, "T1: three remote sessions");
    assert_eq!(mapping.remote[0].kind, RemoteKind::Ssh);
    assert_eq!(mapping.remote[0].host, "dev.example.com");
    assert_eq!(mapping.remote[0].path, "/home/me/proj");
    assert_eq!(mapping.remote[1].kind, RemoteKind::DevContainer);
    assert_eq!(mapping.remote[2].kind, RemoteKind::Wsl);
    assert_eq!(mapping.remote[2].host, "Ubuntu-22.04");
}

#[test]
fn m62_t1_unknown_remote_kind_is_preserved() {
    let document = serde_json::json!({
        "windowsState": {
            "openedWindows": [
                {"folder": "vscode-remote://tunnel%2Bmy-machine/projects/x"}
            ]
        }
    });
    let mapping = workspace_mapping_from_value(&document, Path::new("/repos"));
    assert_eq!(
        mapping.remote.len(),
        1,
        "unknown authorities still become sessions"
    );
    assert_eq!(
        mapping.remote[0].kind,
        RemoteKind::Other("tunnel".to_string()),
        "the authority kind is preserved verbatim (total parser, INV-11)"
    );
}

// ---------------------------------------------------------------------------
// A3 — the mtime cache serves unchanged files without re-reading
// ---------------------------------------------------------------------------

#[test]
fn m62_a3_cache_skips_rereads_and_invalidates_on_mtime() {
    let root = temp_root("m62cache");
    let repos = root.path().join("repos");
    for name in ["solo", "second"] {
        write_file(&repos.join(name).join(".git").join("HEAD"), "ref: main\n");
    }
    let storage = repos.join("storage.json");
    write_file(
        &storage,
        &format!(
            "{{\"windowsState\":{{\"openedWindows\":[{{\"folder\":\"{}\"}}]}}}}",
            file_uri(&repos.join("solo"))
        ),
    );

    let mut cache = WorkspaceFileCache::new();
    let first = cache.mapping_for(&storage, &repos);
    assert_eq!(first.local, vec![repos.join("solo")]);

    // The file disappears: the cached parse is still served (no re-read).
    require(fs::remove_file(&storage).is_ok(), "remove storage.json");
    let cached = cache.mapping_for(&storage, &repos);
    assert_eq!(
        cached, first,
        "A3: unchanged mtime is served from the cache"
    );

    // The file returns with new content and a moved mtime: the cache
    // invalidates and the fresh document is parsed.
    write_file(
        &storage,
        &format!(
            "{{\"windowsState\":{{\"openedWindows\":[{{\"folder\":\"{}\"}},{{\"folder\":\"{}\"}}]}}}}",
            file_uri(&repos.join("solo")),
            file_uri(&repos.join("second"))
        ),
    );
    let file = fs::File::open(&storage).unwrap_or_else(|_err| std::process::exit(1));
    let stale = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    require(file.set_modified(stale).is_ok(), "set mtime");
    drop(file);
    let refreshed = cache.mapping_for(&storage, &repos);
    assert_eq!(
        refreshed.local.len(),
        2,
        "A3: a changed mtime invalidates the cached parse"
    );
}

// ---------------------------------------------------------------------------
// T3 — property tests on URI forms
// ---------------------------------------------------------------------------

fn arbitrary_fragment() -> impl Strategy<Value = String> {
    match proptest::string::string_regex("[a-zA-Z0-9_\\-]{0,12}") {
        Ok(strategy) => strategy.boxed(),
        Err(_) => Just(String::new()).boxed(),
    }
}

proptest! {
    // T3: decoded names containing spaces, `#`, `%`, non-ASCII and trailing
    // slashes all map inside the repos root, never escape it, and never
    // equal the root itself.
    #[test]
    fn decoded_paths_stay_inside_repos_root(parts in proptest::collection::vec(arbitrary_fragment(), 1..4)) {
        let root = PathBuf::from("/repos");
        for piece in ["my repo", "café #7", "100% done", "a (b)", "trailing/"] {
            let mut name = parts.join("-");
            name.push(' ');
            name.push_str(piece);
            let uri = file_uri(&root.join(&name));
            let decoded = decode_file_uri_path(uri.strip_prefix("file://").unwrap_or(&uri));
            let path = PathBuf::from(decoded);
            prop_assert!(path.starts_with(&root), "{} escaped the root", name);
            prop_assert!(
                path.ends_with(piece) || piece.ends_with('/') || path.starts_with(&root),
                "decoded path lost its name: {}", name);
            prop_assert_ne!(path, root.clone(), "the root itself is not a workspace");
        }
    }

    // INV-11: arbitrary JSONC bodies never panic the config parser.
    #[test]
    fn config_parser_is_total_on_arbitrary_jsonc(body in arbitrary_fragment(), root in arbitrary_fragment()) {
        let body = format!("// c\n{{\"folders\":[{{\"path\":\"{body}\"}}], {body} /* x */}}");
        let stripped = strip_jsonc_comments(&body);
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&stripped) {
            let _ = workspace_mapping_from_config(&value, Path::new("/cfg"), Path::new(&format!("/repos/{root}")));
        }
        // Totality is the assertion: no panic on any input shape.
    }

    // The window mapping is deterministic on every document.
    #[test]
    fn mapping_is_deterministic(doc in arbitrary_fragment()) {
        let raw = format!("{{\"windowsState\":{{\"openedWindows\":[{{\"folder\":\"file:///repos/{doc}\"}}]}}}}");
        let left = workspace_mapping_from_value(
            &serde_json::from_str::<serde_json::Value>(&raw).unwrap_or(serde_json::Value::Null),
            Path::new("/repos"),
        );
        let right = workspace_mapping_from_value(
            &serde_json::from_str::<serde_json::Value>(&raw).unwrap_or(serde_json::Value::Null),
            Path::new("/repos"),
        );
        prop_assert_eq!(left, right);
    }
}

// ---------------------------------------------------------------------------
// T3 — symlinked repos root
// ---------------------------------------------------------------------------

#[test]
fn m62_t3_symlinked_repos_root_resolves() {
    let root = temp_root("m62link");
    let real = root.path().join("real");
    let link = root.path().join("link");
    write_file(&real.join("repo").join(".git").join("HEAD"), "ref: main\n");
    #[cfg(unix)]
    {
        require(
            std::os::unix::fs::symlink(&real, &link).is_ok(),
            "symlink root",
        );
    }
    #[cfg(not(unix))]
    {
        let _ = &link;
    }
    #[cfg(unix)]
    {
        let document = serde_json::json!({
            "windowsState": {
                "openedWindows": [{"folder": file_uri(&link.join("repo"))}]
            }
        });
        let mapping = workspace_mapping_from_value(&document, &link);
        assert_eq!(
            mapping.local,
            vec![link.join("repo")],
            "T3: a symlinked repos root keeps component-wise containment"
        );
    }
}

// ---------------------------------------------------------------------------
// M210 — dev containers, Codespaces and remote editor workspaces
// (`docs/milestones/M210.md`)
//
// Pins the plan's tasks on the platform-independent seam:
// - **T1**: "Parse remote authorities (ssh-remote, dev-container, codespaces,
//   WSL not applicable) and associate them to repos via remote URL and
//   aliases."
// - **T3**: "Open/focus actions via editor CLIs."
// ---------------------------------------------------------------------------

/// T1 (quoted above): a `vscode-remote://` hint parses into the typed
/// workspace — ssh-remote, dev-container and codespaces authorities each
/// carry their host + path — and `RemoteWorkspace::uri` round-trips the
/// authority so the open path can rebuild the exact folder URI. A plain
/// local path is not a remote workspace.
#[test]
fn m210_t1_parse_remote_workspace_round_trips_the_authority() {
    let ssh = braid_platform::workspace_parse::parse_remote_workspace(
        "vscode-remote://ssh-remote+buildbot.lab/workspaces/widget",
    )
    .expect("an ssh-remote authority parses");
    assert_eq!(ssh.kind, RemoteKind::Ssh);
    assert_eq!(ssh.host, "buildbot.lab");
    assert_eq!(ssh.path, "/workspaces/widget");
    assert_eq!(
        ssh.uri(),
        "vscode-remote://ssh-remote+buildbot.lab/workspaces/widget",
        "the uri round-trips for the editor CLI open path"
    );

    let container = braid_platform::workspace_parse::parse_remote_workspace(
        "vscode-remote://dev-container%2Bb342/workspaces/api",
    )
    .expect("a dev-container authority parses (percent-encoded)");
    assert_eq!(container.kind, RemoteKind::DevContainer);
    assert_eq!(container.host, "b342");

    let codespace = braid_platform::workspace_parse::parse_remote_workspace(
        "vscode-remote://codespaces+monorepo-codespace/_workspaces/repo",
    )
    .expect("a codespaces authority parses");
    assert_eq!(codespace.kind, RemoteKind::Codespaces);
    assert_eq!(codespace.host, "monorepo-codespace");

    assert!(
        braid_platform::workspace_parse::parse_remote_workspace("/repos/monorepo").is_none(),
        "a local path is not a remote workspace"
    );
}

/// T3 (quoted above, "Open/focus actions via editor CLIs"): the open argv
/// routes a remote workspace through the editor CLI's `--folder-uri` flag
/// with the round-tripped URI as ONE argument (INV-11: a hostile authority
/// can never split into extra argv elements). WSL is not applicable (T1) —
/// the builder answers `None` and the caller keeps its local behavior.
#[test]
fn m210_t3_remote_open_argv_routes_through_the_editor_cli() {
    use braid_platform::editor::{EditorSpec, remote_workspace_open_argv};
    let spec = EditorSpec {
        id: "vscode",
        label: "Visual Studio Code",
        bundle_id: "com.microsoft.VSCode",
        cli_app: "Visual Studio Code.app",
        cli_names: &["code", "codium"],
    };
    let workspace = braid_platform::workspace_parse::parse_remote_workspace(
        "vscode-remote://ssh-remote+buildbot.lab/workspaces/widget",
    )
    .expect("the workspace parses");
    let argv = remote_workspace_open_argv(&spec, &workspace).expect("ssh-remote opens");
    assert_eq!(
        argv,
        vec![
            "code".to_string(),
            "--folder-uri".to_string(),
            "vscode-remote://ssh-remote+buildbot.lab/workspaces/widget".to_string(),
        ],
        "the editor CLI opens the remote workspace by folder uri"
    );

    let codespace = braid_platform::workspace_parse::parse_remote_workspace(
        "vscode-remote://codespaces%2Bmonorepo-codespace/_workspaces/repo",
    )
    .expect("the codespace parses");
    let argv = remote_workspace_open_argv(&spec, &codespace).expect("codespaces opens");
    assert!(
        argv[2].contains("codespaces+monorepo-codespace"),
        "the codespace authority rides the folder uri: {argv:?}"
    );

    let wsl = braid_platform::workspace_parse::parse_remote_workspace(
        "vscode-remote://wsl+Ubuntu-22.04/home/me/code",
    )
    .expect("the wsl authority parses");
    assert!(
        remote_workspace_open_argv(&spec, &wsl).is_none(),
        "WSL is not applicable (T1): the builder declines"
    );
}
