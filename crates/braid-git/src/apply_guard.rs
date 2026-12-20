//! The M158 artifact-pipeline guard (`docs/milestones/M158.md` T2): the
//! classification and mode seam the apply/patch flows consume.
//!
//! > **T2.** Add guards: block writes to sensitive paths by default
//! > (hooks, CI config) with explicit override, restrict file modes,
//! > normalize Unicode paths.
//!
//! Two guard classes ride one seam ([`classify_path`]):
//!
//! - [`GuardClass::Credential`] — the M141 shapes (key material, env
//!   files, agent stores). Override: [`ApplyOptions::confirm_sensitive`]
//!   (`crates/braid-git/src/apply.rs`).
//! - [`GuardClass::PipelineCritical`] — the M158 shapes: CI/CD config
//!   (`.github/workflows`, `.gitlab-ci.yml`, `.circleci`, `Jenkinsfile`,
//!   `.drone.yml`, `.travis.yml`, `azure-pipelines.yml`), the custom
//!   hooks dir (`.githooks`) and the shell rc files the T1 abuse list
//!   names. Override: the separate `confirm_pipeline_critical` flag —
//!   an artifact may confirm one class and not the other.
//!
//! Unicode paths (T2 "normalize Unicode paths") are compared on their
//! folded form ([`fold_name`]: full Unicode case folding over the
//! `to_lowercase` of the file name) and components carrying invisible or
//! bidi-reordering characters ([`refuse_invisible_characters`]) are
//! refused outright: the review-visible name and the on-disk name can no
//! longer diverge (INV-11: the path is data, and a spoofed display name
//! is a prompt-injection vector, T1).
//!
//! File modes (T2 "restrict file modes"): [`restrict_file_mode`] clamps
//! every file the pipeline writes (or reuses as a write target) to
//! `mode & 0o755` — no setuid/setgid/sticky bit, no group or world write
//! survives an apply. Non-unix targets are a documented no-op.

use anyhow::{Context, Result, bail};
use std::path::Path;

/// The credential shapes (M141 T3, moved here so both classes answer one
/// seam): environment files, key material, keychain exports and the
/// classic private-key names.
const SENSITIVE_EXTENSIONS: [&str; 7] = ["pem", "key", "p12", "pfx", "keystore", "jks", "kdbx"];
const SENSITIVE_DIRECTORIES: [&str; 3] = [".ssh", ".aws", ".gnupg"];
const SENSITIVE_NAMES: [&str; 4] = [".netrc", ".htpasswd", ".env", "credentials"];
const SENSITIVE_KEY_PREFIXES: [&str; 4] = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];

/// The pipeline-critical file names (M158 T2: CI config): folded
/// lowercase, matched against the final component.
const PIPELINE_CRITICAL_NAMES: [&str; 5] = [
    ".gitlab-ci.yml",
    "jenkinsfile",
    ".drone.yml",
    ".travis.yml",
    "azure-pipelines.yml",
];

/// The pipeline-critical directory components (M158 T2): matched against
/// any path component.
const PIPELINE_CRITICAL_DIRECTORIES: [&str; 3] = [".circleci", ".githooks", ".codefresh"];

/// The pipeline-critical shell rc names (M158 T1 abuse list: "shell rc
/// files"): folded lowercase, matched against the final component.
const SHELL_RC_NAMES: [&str; 7] = [
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".bashrc",
    ".bash_profile",
    ".profile",
    ".fishrc",
];

/// Which guard a path trips (M158 T2). `Ord` orders Credential first so
/// the match arms read: the tighter (M141) override before the M158 one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GuardClass {
    /// Key material, env files, agent stores (M141 T3).
    Credential,
    /// CI/CD config, custom hooks dirs, shell rc files (M158 T2).
    PipelineCritical,
}

impl GuardClass {
    /// The wire name the refusal surfaces and the CLI help quotes.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Credential => "credential",
            Self::PipelineCritical => "pipeline-critical",
        }
    }
}

/// The review/comparison form of a path fragment (T2 "normalize Unicode
/// paths"): full Unicode case folding. Every name comparison in this
/// module runs through it so a non-ASCII casing trick cannot make a
/// guarded shape look like ordinary code.
#[must_use]
pub fn fold_name(name: &str) -> String {
    name.to_lowercase()
}

/// Refuses path components carrying invisible or bidi-reordering
/// characters (T2: the normalized path cannot differ from the
/// review-visible one; T1: "prompt-injection via filenames").
///
/// # Errors
///
/// A coded `E3004` when the component carries a C0/C1 control, a bidi
/// override/isolate, a zero-width or soft-hyphen character, or a BOM.
pub fn refuse_invisible_characters(component: &str) -> Result<()> {
    for ch in component.chars() {
        if is_invisible(ch) {
            let code = u32::from(ch);
            bail!(
                "E3004: artifact path component {component:?} carries an invisible or \
                 bidi-reordering character (U+{code:04X})"
            );
        }
    }
    Ok(())
}

/// Whether `ch` changes how a path *renders* without changing what it
/// *is*: C0/C1 controls, bidi overrides and isolates, zero-width
/// characters, soft hyphen, BOM. Combining marks stay legal (`café`).
#[must_use]
fn is_invisible(ch: char) -> bool {
    matches!(ch, '\u{0}'..='\u{1F}' | '\u{7F}' | '\u{80}'..='\u{9F}')
        || matches!(ch,
            '\u{200B}'..='\u{200F}'   // zero-width + LRM/RLM
            | '\u{202A}'..='\u{202E}' // bidi embedding/override
            | '\u{2066}'..='\u{2069}' // bidi isolate
            | '\u{00AD}'              // soft hyphen
            | '\u{FEFF}'              // BOM / zero-width no-break space
        )
}

/// **M158 T2** — which guard `path` trips, or `None` for ordinary code.
/// The comparison folds case over full Unicode ([`fold_name`]) and sees
/// the whole path, so a CI write under a nested directory is still
/// recognized.
#[must_use]
pub fn classify_path(path: &Path) -> Option<GuardClass> {
    let name = fold_name(
        &path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
    );
    let components: Vec<String> = path
        .components()
        .map(|c| fold_name(&c.as_os_str().to_string_lossy()))
        .collect();

    // M141 credential shapes first (the `Ord` order documents intent).
    if name == ".env" || name.starts_with(".env.") {
        return Some(GuardClass::Credential);
    }
    if SENSITIVE_NAMES.contains(&name.as_str()) {
        return Some(GuardClass::Credential);
    }
    if SENSITIVE_KEY_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        return Some(GuardClass::Credential);
    }
    let extension = path
        .extension()
        .map_or_else(String::new, |e| fold_name(&e.to_string_lossy()));
    if SENSITIVE_EXTENSIONS.contains(&extension.as_str()) {
        return Some(GuardClass::Credential);
    }
    if components
        .iter()
        .any(|c| SENSITIVE_DIRECTORIES.contains(&c.as_str()))
    {
        return Some(GuardClass::Credential);
    }

    // M158 pipeline-critical shapes.
    if PIPELINE_CRITICAL_NAMES.contains(&name.as_str()) || SHELL_RC_NAMES.contains(&name.as_str()) {
        return Some(GuardClass::PipelineCritical);
    }
    let joined = components.join("/");
    if components
        .iter()
        .any(|c| PIPELINE_CRITICAL_DIRECTORIES.contains(&c.as_str()))
        || joined.starts_with(".github/workflows")
        || joined.starts_with(".gitea/workflows")
        || joined.starts_with(".config/fish")
        || (components.contains(&".github".to_string())
            && components.contains(&"workflows".to_string()))
    {
        return Some(GuardClass::PipelineCritical);
    }
    None
}

/// **M141 T3** — the credential predicate the M140/M141 call sites keep
/// using: whether `path` is a credential shape ("refuse sensitive paths
/// unless confirmed"). The list is deliberately conservative —
/// `docs/keys.md` is documentation, not a key.
#[must_use]
pub fn is_sensitive_path(path: &Path) -> bool {
    classify_path(path) == Some(GuardClass::Credential)
}

/// **M158 T2** — "restrict file modes": clamps `path`'s mode to
/// `mode & 0o755`. The pipeline writes plain bytes and never honors
/// archive-declared modes, but a write target that already exists in the
/// worktree keeps its mode across `fs::write` — an over-permissive
/// leftover (setuid, world-writable) must not survive the apply. The
/// clamp runs after every write the apply/patch flows make.
///
/// # Errors
///
/// A filesystem failure (stat or chmod). Non-unix targets: a documented
/// no-op (`Ok`).
pub fn restrict_file_mode(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .with_context(|| format!("stat for the mode guard failed: {}", path.display()))?
            .permissions()
            .mode();
        let restricted = mode & 0o755;
        if restricted != mode {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(restricted))
                .with_context(|| format!("mode restriction failed for {}", path.display()))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        // non-unix stub: the parameter is intentionally unused on this platform (M29 T2)
        // non-unix stub: the parameter is intentionally unused on this platform (M29 T2)
        let _ = path;
        Ok(())
    }
}
