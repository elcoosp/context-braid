//! Platform-independent parsing of VS Code family `storage.json`
//! (`docs/milestones/M25.md` T1: the "VS Code `storage.json` parser" fuzz
//! target and T2's totality properties).
//!
//! Extracted from the macOS-only workspace scanner so the parsing rules are
//! testable and fuzzable on every OS: the raw JSON text is untrusted content
//! (INV-11 — data, never instructions), so the parser is total (no panic on
//! any input) and can only ever return paths strictly inside the repos root
//! that were declared with a plain `file://` URI.
//!
//! M62 (`docs/milestones/M62.md`) extends the seam into a full workspace
//! mapping: percent-decoded `file://` folder URIs (A1), multi-root
//! `.code-workspace` files reached through `workspace.configPath` and
//! `workspaceIdentifier` (A2), `lastActiveWindow` as the fallback source (T1),
//! and `vscode-remote` authorities (ssh / dev-container / WSL) surfaced as
//! typed remote sessions (T1). A mtime-keyed [`WorkspaceFileCache`] keeps the
//! per-refresh discovery cost under the A3 budget.

use percent_encoding::percent_decode_str;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// M0 H-041: full percent-decoding for `file://` URIs (the old code only
/// replaced `%20`, so unicode, `#`, parentheses and `+` all broke).
///
/// `+` is a literal plus in file URIs; only `%XX` escapes are decoded.
#[must_use]
pub fn decode_file_uri_path(raw: &str) -> String {
    percent_decode_str(raw).decode_utf8_lossy().into_owned()
}

/// Parses the `windowsState.openedWindows` entries of a VS Code family
/// `storage.json` document and returns the workspace folders that are local
/// directories strictly inside `repos_root`.
///
/// Total on every input: malformed JSON, missing fields and non-string
/// folders all yield an empty result instead of a panic (M25 T2). Remote
/// workspaces (`vscode-remote` authority variants) and folders outside the
/// repos root are filtered out, mirroring the macOS scanner's behavior.
#[must_use]
pub fn opened_windows_from_storage_json(raw: &str, repos_root: &Path) -> Vec<PathBuf> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    opened_windows_from_value(&value, repos_root)
}

/// [`opened_windows_from_storage_json`] over an already-parsed document —
/// shared by the raw-text entry point and the macOS scanner, which reads the
/// file straight into a [`serde_json::Value`].
#[must_use]
pub fn opened_windows_from_value(value: &serde_json::Value, repos_root: &Path) -> Vec<PathBuf> {
    let Some(opened) = value
        .pointer("/windowsState/openedWindows")
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for win in opened {
        let Some(folder_uri) = win.get("folder").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if let Some(raw_path) = folder_uri.strip_prefix("file://") {
            // VS Code appends the scheme authority variant `vscode-remote` for
            // remote workspaces; skip anything that is not a plain file path.
            if raw_path.starts_with("vscode") || !raw_path.starts_with('/') {
                continue;
            }
            let decoded = decode_file_uri_path(raw_path);
            let p = Path::new(&decoded);
            if p.starts_with(repos_root) && p != repos_root {
                let pb = p.to_path_buf();
                if !out.contains(&pb) {
                    out.push(pb);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// M62 — full workspace mapping (`docs/milestones/M62.md`)
// ---------------------------------------------------------------------------

/// The remote authority kind of a `vscode-remote` workspace (M62 T1: "remote
/// kinds (ssh/dev-container/WSL) as remote sessions"). Unknown authorities
/// are preserved verbatim in [`RemoteKind::Other`] so the parser stays total
/// (INV-11) and the UI can still show an honest session.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RemoteKind {
    /// `ssh-remote` — a remote host reached over SSH.
    Ssh,
    /// `dev-container` / `attached-container` — a container workspace.
    DevContainer,
    /// `wsl` / `wsl-remote` — a Windows Subsystem for Linux distro.
    Wsl,
    /// `codespaces` — a GitHub Codespaces workspace (M210 T1/T2,
    /// `docs/milestones/M210.md`): promoted out of [`RemoteKind::Other`] so
    /// the resolver can map it to an owner/repo forge ref for the dashboard.
    Codespaces,
    /// Any other authority (`tunnel`, a future kind): preserved verbatim
    /// instead of dropped.
    Other(String),
}

impl RemoteKind {
    /// The authority string this kind was parsed from (`ssh-remote`,
    /// `dev-container`, `wsl`, `codespaces`, …) — round-trips
    /// [`remote_kind_from_authority`].
    #[must_use]
    pub fn authority(&self) -> &str {
        match self {
            RemoteKind::Ssh => "ssh-remote",
            RemoteKind::DevContainer => "dev-container",
            RemoteKind::Wsl => "wsl",
            RemoteKind::Codespaces => "codespaces",
            RemoteKind::Other(kind) => kind,
        }
    }
}

/// Maps a `vscode-remote` authority's kind segment (`ssh-remote`, `wsl-remote`,
/// `codespaces`, …) onto the typed [`RemoteKind`]; unknown kinds survive as
/// [`RemoteKind::Other`] (total parser, INV-11).
#[must_use]
pub fn remote_kind_from_authority(kind: &str) -> RemoteKind {
    match kind {
        "ssh-remote" => RemoteKind::Ssh,
        "dev-container" | "attached-container" => RemoteKind::DevContainer,
        "wsl" | "wsl-remote" => RemoteKind::Wsl,
        "codespaces" => RemoteKind::Codespaces,
        other => RemoteKind::Other(other.to_string()),
    }
}

/// One remote workspace session declared by the editor (M62 T1): the decoded
/// authority detail (`host`) and the path inside the remote filesystem.
/// Untrusted content is data — nothing here is ever executed (INV-11).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RemoteWorkspace {
    /// The remote authority kind.
    pub kind: RemoteKind,
    /// The authority detail after the `+`: hostname, container id or distro.
    pub host: String,
    /// The decoded workspace path inside the remote filesystem.
    pub path: String,
}

impl RemoteWorkspace {
    /// Rebuilds the `vscode-remote://AUTHORITY/PATH` folder URI (M210 T3):
    /// the editor CLI open path passes it verbatim to `--folder-uri`, so a
    /// round-trip through [`parse_remote_workspace`] reconstructs the same
    /// authority the editor declared. The authority is rebuilt from the
    /// typed kind, so a percent-encoded input normalizes to its decoded
    /// `kind+host` form.
    #[must_use]
    pub fn uri(&self) -> String {
        // The parser normalizes `path` to a leading `/`, so strip it here to
        // keep the reconstruction single-slashed (and collapse a legacy
        // multi-slash decode).
        let path = self.path.trim_start_matches('/');
        format!(
            "vscode-remote://{}+{}/{}",
            self.kind.authority(),
            self.host,
            path
        )
    }
}

/// The M62 workspace answer for one editor state: local repositories strictly
/// inside the repos root plus the remote sessions the editor declared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceMapping {
    /// Local repository paths strictly inside the repos root (A1/A2).
    pub local: Vec<PathBuf>,
    /// Remote sessions in declaration order, deduplicated (T1).
    pub remote: Vec<RemoteWorkspace>,
}

/// Strips `//` line comments and `/* */` block comments from a JSONC body
/// (M62 T2: `.code-workspace` files carry comments). String literals are
/// respected; the transform is total and never inspects semantics.
#[must_use]
pub fn strip_jsonc_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(current) = chars.next() {
        if in_string {
            out.push(current);
            if escaped {
                escaped = false;
            } else if current == '\\' {
                escaped = true;
            } else if current == '"' {
                in_string = false;
            }
            continue;
        }
        match current {
            '"' => {
                in_string = true;
                out.push(current);
            }
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        break;
                    }
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Parses one `file://` folder URI into a local repo path strictly inside
/// `repos_root` (M62 A1: full percent-decoding — spaces, unicode, `#`,
/// parentheses and trailing slashes all resolve). `None` for anything that is
/// not a contained local path.
fn local_folder_from_uri(uri: &str, repos_root: &Path) -> Option<PathBuf> {
    let raw_path = uri.strip_prefix("file://")?;
    if raw_path.starts_with("vscode") {
        // Legacy remote form (`vscode-remote/…` inside the path): a session,
        // never a local repo.
        return None;
    }
    if !raw_path.starts_with('/') {
        return None;
    }
    let decoded = decode_file_uri_path(raw_path);
    let p = Path::new(&decoded);
    // Trailing slashes collapse in `Path`, so `/repos/repo/` still matches.
    if p.starts_with(repos_root) && p != repos_root {
        Some(p.to_path_buf())
    } else {
        None
    }
}

/// Parses one workspace URI into a typed remote workspace (M210 T1,
/// `docs/milestones/M210.md`: "Parse remote authorities (ssh-remote,
/// dev-container, codespaces, WSL not applicable)"). The public entry the
/// daemon's ASP hint resolver consults before falling back to the local
/// path check. `None` for anything that is not a remote authority.
#[must_use]
pub fn parse_remote_workspace(uri: &str) -> Option<RemoteWorkspace> {
    remote_session_from_uri(uri)
}

/// Parses a `vscode-remote://AUTHORITY/PATH` URI — or the legacy
/// `file:///vscode-remote/KIND+DETAIL/PATH` form the old scanners skipped —
/// into a typed remote session (M62 T1). `None` for anything else.
fn remote_session_from_uri(uri: &str) -> Option<RemoteWorkspace> {
    if let Some(rest) = uri.strip_prefix("vscode-remote://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let decoded = decode_file_uri_path(authority);
        let (kind, host) = decoded.split_once('+').unwrap_or((decoded.as_str(), ""));
        return Some(RemoteWorkspace {
            kind: remote_kind_from_authority(kind),
            host: host.to_string(),
            path: format!("/{}", decode_file_uri_path(path)),
        });
    }
    let raw_path = uri.strip_prefix("file://")?;
    let body = raw_path.strip_prefix("/vscode-remote/")?;
    let (segment, path) = body.split_once('/').unwrap_or((body, ""));
    let decoded = decode_file_uri_path(segment);
    let (kind, host) = decoded.split_once('+').unwrap_or((decoded.as_str(), ""));
    Some(RemoteWorkspace {
        kind: remote_kind_from_authority(kind),
        host: host.to_string(),
        path: format!("/{}", decode_file_uri_path(path)),
    })
}

/// One window entry's workspace URIs, in the order the document declares
/// them: the `folder` URI, the multi-root `workspace.configPath` and the
/// `workspaceIdentifier` (M62 T1/A2).
fn window_workspace_uris(window: &Value) -> Vec<String> {
    let mut uris = Vec::new();
    if let Some(uri) = window.get("folder").and_then(Value::as_str) {
        uris.push(uri.to_string());
    }
    for pointer in ["/workspace/configPath", "/workspaceIdentifier"] {
        if let Some(uri) = window.pointer(pointer).and_then(Value::as_str) {
            uris.push(uri.to_string());
        }
    }
    uris
}

/// Reads (and JSONC-strips + parses) the `.code-workspace` file a window
/// refers to. The file is untrusted content: every failure yields `None`.
fn read_workspace_config(config_uri: &str) -> Option<Value> {
    let raw_path = config_uri.strip_prefix("file://")?;
    if !raw_path.starts_with('/') {
        return None;
    }
    let decoded = decode_file_uri_path(raw_path);
    let raw = std::fs::read_to_string(Path::new(&decoded)).ok()?;
    serde_json::from_str(&strip_jsonc_comments(&raw)).ok()
}

/// Parses one `folder` entry of a `.code-workspace` document: an absolute
/// `file://`/remote `uri`, or a plain `path` relative to the config file's
/// directory (M62 A2/T1).
fn config_folder_paths(
    folder: &Value,
    config_dir: &Path,
    repos_root: &Path,
    mapping: &mut WorkspaceMapping,
) {
    if let Some(uri) = folder.get("uri").and_then(Value::as_str) {
        classify_workspace_uri(uri, repos_root, mapping);
        return;
    }
    let Some(raw) = folder.get("path").and_then(Value::as_str) else {
        return;
    };
    let candidate = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        config_dir.join(raw)
    };
    push_local(candidate.as_path(), repos_root, mapping);
}

/// Classifies one workspace URI into the mapping: a contained local folder
/// (A1), a `.code-workspace` config resolved from disk and folded in (A2), or
/// a typed remote session (T1). Everything else is ignored.
fn classify_workspace_uri(uri: &str, repos_root: &Path, mapping: &mut WorkspaceMapping) {
    if let Some(session) = remote_session_from_uri(uri) {
        if !mapping.remote.contains(&session) {
            mapping.remote.push(session);
        }
        return;
    }
    if uri.ends_with(".code-workspace") {
        if let Some(config) = read_workspace_config(uri) {
            let config_dir = decode_file_uri_path(uri.strip_prefix("file://").unwrap_or(uri))
                .rsplit_once('/')
                .map_or_else(|| PathBuf::from("/"), |(dir, _)| PathBuf::from(dir));
            let folded = workspace_mapping_from_config(&config, &config_dir, repos_root);
            merge_mappings(mapping, folded);
        }
        return;
    }
    if let Some(local) = local_folder_from_uri(uri, repos_root) {
        push_local(&local, repos_root, mapping);
    }
}

/// Inserts a path into `mapping.local` when it sits strictly inside the repos
/// root, deduplicated.
fn push_local(path: &Path, repos_root: &Path, mapping: &mut WorkspaceMapping) {
    let unseen = !mapping.local.iter().any(|seen| seen.as_path() == path);
    if path.starts_with(repos_root) && path != repos_root && unseen {
        mapping.local.push(path.to_path_buf());
    }
}

/// Folds a `.code-workspace` mapping into the window mapping, preserving both
/// orders and deduplicating.
fn merge_mappings(target: &mut WorkspaceMapping, extra: WorkspaceMapping) {
    for path in extra.local {
        if !target.local.contains(&path) {
            target.local.push(path);
        }
    }
    for session in extra.remote {
        if !target.remote.contains(&session) {
            target.remote.push(session);
        }
    }
}

/// Parses a `.code-workspace` document into a [`WorkspaceMapping`] (M62 A2:
/// "Multi-root workspaces map to all contained repos"): every `folders` entry
/// — an absolute `uri` or a `path` relative to the config file — contributes
/// its repo, remote entries contribute their session, comments and settings
/// are tolerated, and folders outside `repos_root` never leak in.
#[must_use]
pub fn workspace_mapping_from_config(
    config: &Value,
    config_dir: &Path,
    repos_root: &Path,
) -> WorkspaceMapping {
    let mut mapping = WorkspaceMapping::default();
    let Some(folders) = config.get("folders").and_then(Value::as_array) else {
        return mapping;
    };
    for folder in folders {
        config_folder_paths(folder, config_dir, repos_root, &mut mapping);
    }
    mapping
}

/// Parses a VS Code family `storage.json` document into the full M62
/// [`WorkspaceMapping`]: `windowsState.openedWindows` plus the
/// `lastActiveWindow` fallback (T1), each window's `folder`,
/// `workspace.configPath` and `workspaceIdentifier` (A2), local folders
/// strictly inside `repos_root` (A1) and typed remote sessions (T1). Total on
/// every input; referenced `.code-workspace` files are read from disk as
/// data (INV-11) and simply contribute nothing when unreadable.
#[must_use]
pub fn workspace_mapping_from_value(value: &Value, repos_root: &Path) -> WorkspaceMapping {
    let Some(state) = value.pointer("/windowsState") else {
        return WorkspaceMapping::default();
    };
    let mut mapping = WorkspaceMapping::default();
    let mut uris: Vec<String> = Vec::new();
    if let Some(opened) = state.get("openedWindows").and_then(Value::as_array) {
        for window in opened {
            uris.extend(window_workspace_uris(window));
        }
    }
    // T1: `lastActiveWindow` participates too — when `openedWindows` is
    // absent it is the only source, otherwise it merges in and dedupes.
    if let Some(last) = state.get("lastActiveWindow") {
        uris.extend(window_workspace_uris(last));
    }
    for uri in &uris {
        classify_workspace_uri(uri, repos_root, &mut mapping);
    }
    mapping
}

/// One mtime-keyed discovery result: the file's mtime plus the fully
/// derived [`WorkspaceMapping`]. Caching the mapping (not the raw document)
/// keeps a cached refresh at stat-plus-clone cost; a missing file keeps
/// serving its last-good mapping — the H-031 contract, failed refreshes
/// never wipe good data (INV-13: bounded, honest).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CachedDiscovery {
    mtime: Option<SystemTime>,
    mapping: WorkspaceMapping,
}

/// The A3 discovery cache: parses each workspace file at most once per
/// `mtime` ("Discovery cost < 5 ms per refresh (cached by mtime)"). A file
/// that disappeared since the last parse keeps serving its last-good
/// mapping — the same last-good contract the forge worker holds (H-031) —
/// and any observed mtime change re-parses. The entry set is bounded (INV-13).
#[derive(Debug, Default)]
pub struct WorkspaceFileCache {
    entries: HashMap<PathBuf, CachedDiscovery>,
}

impl WorkspaceFileCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the [`WorkspaceMapping`] for `file` — a VS Code family
    /// `storage.json` or a `.code-workspace` bundle (dispatched by suffix).
    /// Unchanged files are served from the mtime cache without a re-read;
    /// unreadable-but-cached files keep their last-good mapping (A3).
    #[must_use]
    pub fn mapping_for(&mut self, file: &Path, repos_root: &Path) -> WorkspaceMapping {
        if self.entries.len() > 64 {
            self.entries.clear(); // INV-13: bounded cache, full reset is safe
        }
        let mtime = std::fs::metadata(file)
            .ok()
            .and_then(|meta| meta.modified().ok());
        if let Some(entry) = self.entries.get(file) {
            match (mtime, entry.mtime) {
                // The file cannot be stat'ed: serve the last-good mapping.
                (None, _) => return entry.mapping.clone(),
                // Unchanged since the cached parse: cache hit (A3).
                (Some(now), Some(cached)) if now == cached => return entry.mapping.clone(),
                // Fresh stat or a changed mtime: re-parse below.
                _ => {}
            }
        }
        let mapping = Self::parse_and_map(file, repos_root);
        self.entries.insert(
            file.to_path_buf(),
            CachedDiscovery {
                mtime,
                mapping: mapping.clone(),
            },
        );
        mapping
    }

    /// Reads and parses `file` once, then derives the mapping through the
    /// storage.json or `.code-workspace` entry point (suffix dispatch).
    fn parse_and_map(file: &Path, repos_root: &Path) -> WorkspaceMapping {
        let parsed = std::fs::read_to_string(file)
            .ok()
            .and_then(|raw| serde_json::from_str(&strip_jsonc_comments(&raw)).ok());
        match parsed {
            None => WorkspaceMapping::default(),
            Some(value) if file.extension().is_some_and(|ext| ext == "code-workspace") => {
                let config_dir = file
                    .parent()
                    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
                workspace_mapping_from_config(&value, &config_dir, repos_root)
            }
            Some(value) => workspace_mapping_from_value(&value, repos_root),
        }
    }
}
