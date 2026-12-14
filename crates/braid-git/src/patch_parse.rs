//! The M141 T1 parsers (`docs/milestones/M141.md`): unified diff / git
//! patch, SEARCH/REPLACE blocks and path-annotated code fences, with
//! confidence scoring.
//!
//! Split from the patch flow for the M1 A3 source-file budget; the
//! public surface rides `crate::patch` re-exports. Every parser treats
//! the response as data (INV-11): paths are extracted and normalized
//! through the M140 [`crate::apply::normalize_entry_path`], never
//! executed, and a path the conventions cannot resolve stays `None`
//! (the applier reports it as a conflict instead of guessing).

use crate::apply::normalize_entry_path;
use crate::patch::{
    PatchConfidence, PatchDocument, PatchEdit, PatchEntry, PatchHunk, PatchLimits, PatchLine,
    PatchLineKind, PatchSource,
};
use anyhow::{Context, Result, bail};

/// The upper bound on a single convention block's scan (INV-13: a
/// malformed marker cannot pull the whole file into one parse).
const MAX_BLOCK_LINES: usize = 5_000;

/// One convention parse result before path normalization.
pub(crate) struct RawEntry {
    pub path: Option<PathBuf>,
    pub raw_path: String,
    pub edit: PatchEdit,
    pub source: crate::patch::PatchSource,
    pub confidence: PatchConfidence,
    pub warnings: Vec<String>,
}

use std::path::{Path, PathBuf};

/// Parses the response into entries (T1). Oversize patches are refused
/// (INV-13); unresolvable shapes degrade to warnings and skipped
/// regions, never guesses.
///
/// # Errors
///
/// [`anyhow::Error`] when the patch exceeds [`PatchLimits::max_bytes`]
/// or an entry's path is hostile (normalization refuses it).
pub(crate) fn parse(text: &str, limits: &PatchLimits) -> Result<PatchDocument> {
    if text.len() > limits.max_bytes {
        bail!(
            "E3004: patch is {} bytes over the {} cap",
            text.len(),
            limits.max_bytes
        );
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut entries: Vec<RawEntry> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index];
        if line.starts_with("diff --git ") {
            index = parse_unified_section(&lines, index, limits, &mut entries);
        } else if line.starts_with("--- ") && index + 1 < lines.len() {
            // A bare unified diff (no `diff --git` header).
            index = parse_unified_section(&lines, index, limits, &mut entries);
        } else if line.starts_with("<<<<<<< SEARCH") {
            index = parse_search_replace(&lines, index, &mut entries, warnings.as_mut());
        } else if line.starts_with("```") {
            // A fence either opens a SEARCH/REPLACE block (lookahead) or
            // carries whole-file content.
            let marker_ahead = lines[index..(lines.len()).min(index + 4)]
                .iter()
                .any(|l| l.starts_with("<<<<<<< SEARCH"));
            if marker_ahead {
                index = skip_to_marker(&lines, index);
            } else {
                index = parse_fence(&lines, index, &mut entries, warnings.as_mut());
            }
        } else {
            index += 1;
        }
    }
    if entries.len() > limits.max_files {
        bail!(
            "E3004: patch carries {} entries over the {} cap",
            entries.len(),
            limits.max_files
        );
    }
    let mut out = Vec::with_capacity(entries.len());
    for raw in entries {
        let path = match &raw.path {
            Some(path) => Some(
                normalize_entry_path(&path.to_string_lossy())
                    .with_context(|| format!("patch path {:?} is hostile", raw.raw_path))?,
            ),
            None => None,
        };
        out.push(PatchEntry {
            path,
            raw_path: raw.raw_path,
            edit: raw.edit,
            source: raw.source,
            confidence: raw.confidence,
            warnings: raw.warnings,
        });
    }
    Ok(PatchDocument {
        entries: out,
        warnings,
    })
}

/// Parses one `diff --git` (or bare `--- a/…`) unified-diff section (T1)
/// into at most one entry, consuming its hunks. Returns the scan cursor.
fn parse_unified_section(
    lines: &[&str],
    start: usize,
    limits: &PatchLimits,
    entries: &mut Vec<RawEntry>,
) -> usize {
    let mut index = start;
    let mut old_path: Option<String> = None;
    let mut new_path: Option<String> = None;
    let mut hunks: Vec<PatchHunk> = Vec::new();
    while index < lines.len() {
        let line = lines[index];
        if let Some(rest) = line.strip_prefix("--- ") {
            old_path = Some(rest.trim().to_string());
            index += 1;
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            new_path = Some(rest.trim().to_string());
            index += 1;
        } else if line.starts_with("@@ ") {
            match parse_hunk_header(line) {
                Some(header) => {
                    let mut hunk = header;
                    index += 1;
                    while index < lines.len() {
                        let body = lines[index];
                        if body.starts_with("@@ ") {
                            break;
                        }
                        if body.starts_with('\\') {
                            index += 1;
                            continue;
                        }
                        let (kind, text) = match body.chars().next() {
                            Some(' ') => (PatchLineKind::Context, body[1..].to_string()),
                            Some('+') => (PatchLineKind::Add, body[1..].to_string()),
                            Some('-') => (PatchLineKind::Delete, body[1..].to_string()),
                            _ if body.is_empty() => (PatchLineKind::Context, String::new()),
                            _ => break,
                        };
                        hunk.lines.push(PatchLine { kind, text });
                        index += 1;
                    }
                    hunks.push(hunk);
                }
                None => {
                    index += 1;
                }
            }
        } else if line.starts_with("diff --git ") {
            if index == start {
                index += 1;
                continue;
            }
            break;
        } else if hunks.is_empty()
            && (line.starts_with("index ")
                || line.starts_with("new file mode")
                || line.starts_with("deleted file mode")
                || line.starts_with("similarity ")
                || line.starts_with("rename "))
        {
            index += 1;
        } else {
            break;
        }
        if hunks.len() > limits.max_hunks_per_file {
            break;
        }
    }
    if hunks.is_empty() {
        return index;
    }
    // The target path prefers the new-name side (`+++ b/…`); a deleted
    // file's target is its old-name side (`--- a/…`, the `+++` side is
    // `/dev/null`).
    let is_delete = new_path.as_deref().is_some_and(|p| p == "/dev/null");
    let target = if is_delete {
        old_path.clone()
    } else {
        new_path.clone().or_else(|| old_path.clone())
    };
    let stripped = target.as_deref().map(strip_diff_prefix);
    let edit = if is_delete {
        PatchEdit::DeleteFile
    } else {
        PatchEdit::Hunks { hunks }
    };
    entries.push(RawEntry {
        path: stripped
            .as_deref()
            .and_then(|p| Path::new(p).to_str().map(PathBuf::from)),
        raw_path: stripped.unwrap_or_default(),
        edit,
        source: PatchSource::UnifiedDiff,
        // Git headers are authoritative (T1); a bare diff (no
        // `diff --git`) is one grade down.
        confidence: if lines[start].starts_with("diff --git ") {
            PatchConfidence::High
        } else {
            PatchConfidence::Medium
        },
        warnings: Vec::new(),
    });
    index
}

/// Strips the `a/` / `b/` diff prefixes and `/dev/null` sentinels.
fn strip_diff_prefix(path: &str) -> String {
    let path = path.trim();
    if path == "/dev/null" {
        return String::new();
    }
    path.strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path)
        .to_string()
}

/// Parses one `@@ -a[,b] +c[,d] @@` header (T1).
fn parse_hunk_header(line: &str) -> Option<PatchHunk> {
    let rest = line.strip_prefix("@@ ")?;
    let span = rest.split(" @@").next()?;
    let mut parts = span.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let parse_side = |side: &str| -> Option<(u32, u32)> {
        let mut halves = side.split(',');
        let start = halves.next()?.parse::<u32>().ok()?;
        let count = halves
            .next()
            .and_then(|c| c.parse::<u32>().ok())
            .unwrap_or(1);
        Some((start, count))
    };
    let (old_start, old_count) = parse_side(old)?;
    let (new_start, new_count) = parse_side(new)?;
    Some(PatchHunk {
        old_start,
        old_count,
        new_start,
        new_count,
        lines: Vec::new(),
    })
}

/// Parses one SEARCH/REPLACE block (T1), resolving the target path from
/// the adjacent convention lines. Returns the scan cursor past the block.
fn parse_search_replace(
    lines: &[&str],
    start: usize,
    entries: &mut Vec<RawEntry>,
    warnings: &mut Vec<String>,
) -> usize {
    let mut index = start + 1;
    let mut search: Vec<&str> = Vec::new();
    let mut replace: Vec<&str> = Vec::new();
    let mut phase = 0u8; // 0 = search side, 1 = replace side
    let mut terminated = false;
    while index < lines.len() && index - start <= MAX_BLOCK_LINES {
        let line = lines[index];
        if phase == 0 && line.starts_with("=======") {
            phase = 1;
            index += 1;
            continue;
        }
        if line.starts_with(">>>>>>> REPLACE") || line.starts_with(">>>>>>> UPDATE") {
            terminated = true;
            index += 1;
            break;
        }
        if phase == 0 {
            search.push(line);
        } else {
            replace.push(line);
        }
        index += 1;
    }
    if !terminated {
        warnings.push("skipped an unterminated SEARCH/REPLACE block".to_string());
        return index;
    }
    let (resolved, confidence, mut path_warnings) = resolve_path_before(lines, start);
    path_warnings.push("the SEARCH/REPLACE path rides adjacent convention lines".to_string());
    entries.push(RawEntry {
        path: resolved.map(PathBuf::from),
        raw_path: raw_path_before(lines, start),
        edit: PatchEdit::SearchReplace {
            search: join_block(&search),
            replace: join_block(&replace),
        },
        source: PatchSource::SearchReplace,
        confidence,
        warnings: path_warnings,
    });
    index
}

/// Skips to the `<<<<<<< SEARCH` marker line (a fence opened right
/// before a block; the block parser owns the content).
fn skip_to_marker(lines: &[&str], fence_index: usize) -> usize {
    let mut index = fence_index;
    while index < lines.len() && !lines[index].starts_with("<<<<<<< SEARCH") {
        index += 1;
    }
    index
}

/// Parses one path-annotated code fence (T1): ` ```lang path ` with the
/// path on the fence line, or a `## File:`/`###` heading above it.
fn parse_fence(
    lines: &[&str],
    start: usize,
    entries: &mut Vec<RawEntry>,
    warnings: &mut Vec<String>,
) -> usize {
    let open = lines[start];
    let mut index = start + 1;
    let mut content: Vec<&str> = Vec::new();
    while index < lines.len() && index - start <= MAX_BLOCK_LINES {
        if lines[index].starts_with("```") {
            index += 1;
            break;
        }
        content.push(lines[index]);
        index += 1;
    }
    if index >= lines.len() && content.is_empty() {
        warnings.push("skipped an unterminated code fence".to_string());
        return index;
    }
    let fence_path = fence_line_path(open);
    let (resolved, confidence, mut path_warnings) = if fence_path.is_some() {
        (fence_path.clone(), PatchConfidence::Medium, Vec::new())
    } else {
        let (resolved, confidence, extra) = resolve_path_before(lines, start);
        if resolved.is_none() {
            // A decorative fence (no target) is skipped, not an error.
            warnings.push(format!(
                "skipped a code fence without a resolvable path ({open:?})"
            ));
            return index;
        }
        (resolved, confidence, extra)
    };
    path_warnings.push("whole-file fence content replaces the target".to_string());
    entries.push(RawEntry {
        path: resolved.map(PathBuf::from),
        raw_path: fence_path.unwrap_or_else(|| raw_path_before(lines, start)),
        edit: PatchEdit::Full {
            content: join_block(&content),
        },
        source: PatchSource::PathFence,
        confidence,
        warnings: path_warnings,
    });
    index
}

/// The path tokens on a fence-open line (T1: ` ```lang path `).
fn fence_line_path(open: &str) -> Option<String> {
    let tokens: Vec<&str> = open
        .strip_prefix("```")
        .unwrap_or("")
        .split_whitespace()
        .collect();
    let candidate = tokens.get(1).or_else(|| {
        // ` ```path/file.ext ` with no language token: a path-looking
        // single token that carries a separator.
        tokens
            .first()
            .filter(|token| token.contains('/') && looks_like_path(token))
    })?;
    looks_like_path(candidate).then(|| (*candidate).to_string())
}

/// The raw path text before a block (review evidence; never applied).
fn raw_path_before(lines: &[&str], marker: usize) -> String {
    let mut back = marker.saturating_sub(1);
    for _ in 0..4 {
        let Some(line) = lines.get(back) else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            back = back.saturating_sub(1);
            continue;
        }
        if looks_like_path(trimmed) {
            return trimmed.trim_end_matches(':').to_string();
        }
        break;
    }
    String::new()
}

/// Resolves the target path from the lines before a marker (T1): a
/// fence-open path, a `## File:`/`###` heading, or an adjacent bare path
/// line. Returns `(path, confidence, warnings)`.
fn resolve_path_before(
    lines: &[&str],
    marker: usize,
) -> (Option<String>, PatchConfidence, Vec<String>) {
    let mut warnings = Vec::new();
    let mut back = marker.saturating_sub(1);
    // The convention shape `path\n```lang\n<<<<<<< SEARCH` walks one
    // fence; that fence does not demote the path's certainty.
    let mut fence_seen = false;
    // The walk is bounded twice: by the hop count *and* by the line
    // window, so a pathological run of fences cannot loop.
    for hop in 0..6usize {
        let Some(line) = lines.get(back) else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            back = back.saturating_sub(1);
            continue;
        }
        if trimmed.starts_with("```") {
            if let Some(path) = fence_line_path(trimmed) {
                return (Some(path), PatchConfidence::High, warnings);
            }
            // The fence is part of the convention shape, not a content
            // hop: the path line behind it stays "adjacent".
            fence_seen = true;
            back = back.saturating_sub(1);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## File:") {
            let candidate = rest.trim().trim_end_matches(':').to_string();
            if looks_like_path(&candidate) {
                return (Some(candidate), PatchConfidence::Medium, warnings);
            }
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            let candidate = rest.trim().trim_end_matches(':').to_string();
            if looks_like_path(&candidate) {
                return (Some(candidate), PatchConfidence::Medium, warnings);
            }
        }
        if looks_like_path(trimmed) {
            if hop == 0 || fence_seen {
                // Directly adjacent bare path line (the Aider shape), or
                // the path line behind the block's opening fence.
                return (
                    Some(trimmed.trim_end_matches(':').to_string()),
                    PatchConfidence::High,
                    warnings,
                );
            }
            warnings.push("the path line is not adjacent to the block".to_string());
            return (
                Some(trimmed.trim_end_matches(':').to_string()),
                PatchConfidence::Low,
                warnings,
            );
        }
        break;
    }
    warnings.push("no path convention matched before the block".to_string());
    (None, PatchConfidence::Low, warnings)
}

/// Whether a line reads as a repo-relative path (no spaces, carries a
/// separator or an extension, and is not a marker).
pub(crate) fn looks_like_path(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty()
        || line.contains(' ')
        || line.starts_with("```")
        || line.starts_with("<<")
        || line.starts_with("==")
        || line.starts_with(">>")
        || line.starts_with('#')
        || line.len() > 200
    {
        return false;
    }
    line.contains('/') || line.contains('.')
}

/// Joins block lines with newlines and a trailing newline (the POSIX
/// text-file convention the pipeline writes).
fn join_block(lines: &[&str]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}
