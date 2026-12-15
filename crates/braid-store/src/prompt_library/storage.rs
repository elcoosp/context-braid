//! The M149 prompt-library storage half (`docs/milestones/M149.md`
//! T1/T2/T3): the folder scan that parses Markdown + frontmatter
//! documents, the import/export pair and the starter library. The scan
//! is bounded (INV-13) and treats every file as untrusted data (INV-11):
//! a document that does not parse is reported, never guessed.

use super::{
    InvalidPrompt, LibraryScan, MAX_DESCRIPTION_BYTES, MAX_LIBRARY_FILES, MAX_NAME_BYTES,
    MAX_PROMPT_BYTES, PromptDocument, PromptFrontmatter, PromptScope,
};
use crate::cas::hash_hex;
use anyhow::{Context, Result};
use std::path::Path;

/// The frontmatter shape the parser reads (T1). `tags` accepts both the
/// YAML list form and the comma-separated string form; the coercion is
/// total on untrusted input (INV-11).
#[derive(Debug, serde::Deserialize)]
struct FrontmatterDoc {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    tags: Option<serde_yaml_ng::Value>,
}

/// Coerces the `tags` frontmatter value into the tag list: a YAML
/// sequence maps item by item, a scalar string splits on commas, and
/// anything else is `None` (the caller reports the document invalid).
fn coerce_tags(value: Option<&serde_yaml_ng::Value>) -> Option<Vec<String>> {
    let Some(value) = value else {
        return Some(Vec::new());
    };
    match value {
        serde_yaml_ng::Value::Sequence(items) => {
            let mut tags = Vec::with_capacity(items.len());
            for item in items {
                let Some(text) = item.as_str() else {
                    return None;
                };
                tags.push(text.trim().to_string());
            }
            Some(tags)
        }
        serde_yaml_ng::Value::String(text) => Some(
            text.split(',')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .map(str::to_string)
                .collect(),
        ),
        serde_yaml_ng::Value::Null => Some(Vec::new()),
        _ => None,
    }
}

/// Splits one source file into `(frontmatter, body)`: the file must open
/// with the `---` fence and close it with a second `---` line. Returns
/// `None` when the fence shape is wrong (the caller reports the file
/// invalid, INV-11).
fn split_frontmatter(source: &str) -> Option<(&str, &str)> {
    let rest = source.strip_prefix("---\n")?;
    let close = rest.find("\n---")?;
    let frontmatter = &rest[..close];
    let after = &rest[close + 1..];
    let body = after.strip_prefix("---\n").unwrap_or(after);
    Some((frontmatter, body))
}

/// Parses one document's source bytes; `Err` carries the bounded,
/// content-free reason (INV-11).
fn parse_document(path: &Path, bytes: &[u8]) -> std::result::Result<PromptDocument, String> {
    let parsed = std::str::from_utf8(bytes)
        .map_err(|_| "not valid utf-8".to_string())
        .and_then(|text| {
            split_frontmatter(text).ok_or_else(|| "missing --- frontmatter fence".to_string())
        })?;
    let (front, body) = parsed;
    let doc: FrontmatterDoc = serde_yaml_ng::from_str(front)
        .map_err(|error| format!("frontmatter does not parse: {error}"))?;
    if doc.name.is_empty() {
        return Err("frontmatter name is empty".to_string());
    }
    if doc.name.len() > MAX_NAME_BYTES {
        return Err("frontmatter name exceeds the length cap".to_string());
    }
    let tags = coerce_tags(doc.tags.as_ref())
        .ok_or_else(|| "frontmatter tags are not a list or string".to_string())?;
    let scope = match doc.scope.as_deref() {
        None | Some("") => PromptScope::Global,
        Some(value) => PromptScope::parse(value)
            .ok_or_else(|| format!("unknown scope `{value}` (global|project|repo)"))?,
    };
    let description = doc.description.unwrap_or_default();
    if description.len() > MAX_DESCRIPTION_BYTES {
        return Err("description exceeds the length cap".to_string());
    }
    Ok(PromptDocument {
        frontmatter: PromptFrontmatter {
            name: doc.name,
            description,
            scope,
            tags,
        },
        body: body.to_string(),
        source_path: path.to_path_buf(),
        sha256: hash_hex(bytes),
    })
}

/// One scan candidate: the file name and the metadata fingerprint.
pub(crate) struct ScanCandidate {
    /// The base name of the `.md` file.
    pub(crate) file_name: String,
    /// The file size in bytes.
    pub(crate) len: u64,
    /// The mtime in nanos since the epoch (0 when unreadable).
    pub(crate) modified_nanos: u128,
}

/// Collects the top-level `.md` candidates of `folder`, sorted by file
/// name (deterministic, INV-13 bounded).
///
/// # Errors
///
/// [`anyhow::Error`] when the folder cannot be read.
pub(crate) fn candidates(folder: &Path) -> Result<Vec<ScanCandidate>> {
    let entries = std::fs::read_dir(folder)
        .with_context(|| format!("reading the prompt library folder {}", folder.display()))?;
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| "reading a library entry")?;
        let path = entry.path();
        if path.extension().map_or(true, |ext| ext != "md") {
            continue;
        }
        let metadata = entry
            .metadata()
            .with_context(|| "reading library metadata")?;
        if !metadata.is_file() {
            continue;
        }
        let modified_nanos = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0_u128, |duration| duration.as_nanos());
        out.push(ScanCandidate {
            file_name: path
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            len: metadata.len(),
            modified_nanos,
        });
    }
    out.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    Ok(out)
}

/// Scans the library folder (T1): every top-level `.md` file parses into
/// a [`PromptDocument`] or lands in [`LibraryScan::invalid`] with a
/// reason. Deterministic (name order) and bounded (INV-13).
///
/// # Errors
///
/// [`anyhow::Error`] when the folder cannot be read; per-file problems
/// are reported through [`LibraryScan::invalid`], not errors.
pub fn scan_library(folder: &Path) -> Result<LibraryScan> {
    let mut scan = LibraryScan::default();
    for candidate in candidates(folder)? {
        let path = folder.join(&candidate.file_name);
        if scan.documents.len() + scan.invalid.len() >= MAX_LIBRARY_FILES {
            scan.invalid.push(InvalidPrompt {
                path,
                reason: "library file cap exceeded".to_string(),
            });
            continue;
        }
        if candidate.len > MAX_PROMPT_BYTES {
            scan.invalid.push(InvalidPrompt {
                path,
                reason: "document exceeds the size cap".to_string(),
            });
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                scan.invalid.push(InvalidPrompt {
                    path,
                    reason: format!("unreadable: {error}"),
                });
                continue;
            }
        };
        match parse_document(&path, &bytes) {
            Ok(document) => scan.documents.push(document),
            Err(reason) => scan.invalid.push(InvalidPrompt { path, reason }),
        }
    }
    Ok(scan)
}

/// The report of one import run (T2; INV-14 idempotent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportReport {
    /// Files copied into the library.
    pub imported: usize,
    /// Files skipped because the library already carries that name.
    pub skipped_existing: usize,
    /// Files the scan refused (INV-11 — reported, never copied).
    pub invalid: usize,
}

/// The base file name of a scanned document ("prompt.md" when the name
/// cannot be represented).
fn file_name_of(document: &PromptDocument) -> String {
    document.source_path.file_name().map_or_else(
        || "prompt.md".to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Exports the valid documents of the library at `from` into the plain
/// folder `to` (T2: git-friendly file storage). Existing files in `to`
/// are overwritten; invalid files are never exported (INV-11).
///
/// # Errors
///
/// [`anyhow::Error`] when either folder cannot be read or written.
pub fn export_folder(from: &Path, to: &Path) -> Result<usize> {
    let scan = scan_library(from)?;
    std::fs::create_dir_all(to).with_context(|| "creating the export folder")?;
    let mut exported = 0_usize;
    for document in &scan.documents {
        let bytes = std::fs::read(&document.source_path)
            .with_context(|| "reading a document for export")?;
        std::fs::write(to.join(file_name_of(document)), bytes)
            .with_context(|| "writing an exported document")?;
        exported += 1;
    }
    Ok(exported)
}

/// Imports the valid `.md` documents of the plain folder `from` into the
/// library at `to` (T2). Idempotent (INV-14): a file whose name already
/// exists in the library is skipped, never overwritten; invalid files are
/// never imported (INV-11).
///
/// # Errors
///
/// [`anyhow::Error`] when either folder cannot be read or written.
pub fn import_folder(from: &Path, to: &Path) -> Result<ImportReport> {
    let scan = scan_library(from)?;
    std::fs::create_dir_all(to).with_context(|| "creating the library folder")?;
    let mut report = ImportReport {
        invalid: scan.invalid.len(),
        ..ImportReport::default()
    };
    for document in &scan.documents {
        let destination = to.join(file_name_of(document));
        if destination.exists() {
            report.skipped_existing += 1;
            continue;
        }
        let bytes = std::fs::read(&document.source_path)
            .with_context(|| "reading a document for import")?;
        std::fs::write(&destination, bytes).with_context(|| "writing an imported document")?;
        report.imported += 1;
    }
    Ok(report)
}

/// The starter library (T3): code review, bug fix, test generation and
/// migration, as frontmatter Markdown ready to drop into a fresh folder.
const STARTER_REVIEW: &str = "---\nname: code-review\ndescription: Review the current diff for bugs, risks and missing tests\nscope: repo\ntags: review, quality\n---\nReview the repository `{{repo}}`, branch `{{branch}}`.\n\nDiff to review:\n\n{{diff}}\n\nFlag correctness bugs, security risks and missing tests. Answer with a\nshort findings list, each finding with file, line and severity.\n";
const STARTER_BUG_FIX: &str = "---\nname: bug-fix\ndescription: Turn a failing test into a minimal, verified fix proposal\nscope: repo\ntags: fix, tests\n---\nRepository `{{repo}}`, branch `{{branch}}`. The following tests fail:\n\n{{failing_tests}}\n\nCurrent diff (if any):\n\n{{diff}}\n\nPropose the minimal fix: root cause first, then the patch. Do not\nrefactor beyond the fix. Verify the failing tests pass.\n";
const STARTER_TEST_GENERATION: &str = "---\nname: test-generation\ndescription: Generate tests for the selected code against the repo conventions\nscope: repo\ntags: tests\n---\nRepository `{{repo}}`, branch `{{branch}}`. Generate tests for:\n\n{{selection}}\n\nCover the happy path, the boundary cases and one failure mode each.\nFollow the repository's existing test style and placement.\n";
const STARTER_MIGRATION: &str = "---\nname: migration\ndescription: Plan and execute a mechanical migration over the diff\nscope: repo\ntags: migration, refactor\n---\nRepository `{{repo}}`, branch `{{branch}}`. Migration plan for the\ncurrent state:\n\n{{diff}}\n\nSteps: inventory the affected sites, apply the mechanical rewrite,\nkeep each step compiling, finish with the verification commands.\n";

/// The starter library (T3), name-sorted: `(file name, markdown)`.
#[must_use]
pub fn starter_library() -> Vec<(&'static str, &'static str)> {
    vec![
        ("bug-fix.md", STARTER_BUG_FIX),
        ("code-review.md", STARTER_REVIEW),
        ("migration.md", STARTER_MIGRATION),
        ("test-generation.md", STARTER_TEST_GENERATION),
    ]
}

/// Writes the starter library (T3) into `folder` (created when missing).
/// Idempotent (INV-14): a starter whose file already exists is never
/// overwritten; the return count is the files actually written.
///
/// # Errors
///
/// [`anyhow::Error`] when the folder or a starter file cannot be written.
pub fn init_folder(folder: &Path) -> Result<usize> {
    std::fs::create_dir_all(folder).with_context(|| "creating the library folder")?;
    let mut written = 0_usize;
    for (file_name, markdown) in starter_library() {
        let path = folder.join(file_name);
        if path.exists() {
            continue;
        }
        std::fs::write(&path, markdown).with_context(|| format!("writing starter {file_name}"))?;
        written += 1;
    }
    Ok(written)
}
