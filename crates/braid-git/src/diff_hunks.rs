//! Mechanical M1 A3 split from `diff.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `diff.rs` re-exports these items.

/// One structured change inside a hunk (T2). Numbers are 1-based; `0`
/// marks the side the line does not exist on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HunkLine {
    /// `-` (removed), `+` (added) or ` ` (context).
    pub kind: String,
    /// 1-based old-file line number, `0` for additions.
    pub old_number: u32,
    /// 1-based new-file line number, `0` for deletions.
    pub new_number: u32,
    /// The line content without its terminator.
    pub content: String,
}

/// One structured hunk (T2): a contiguous change region with absolute
/// 1-based line numbers into both sides.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Hunk {
    /// 1-based first line of the region in the old file.
    pub old_start: u32,
    /// Old-file lines the region covers (0 for pure additions).
    pub old_lines: u32,
    /// 1-based first line of the region in the new file.
    pub new_start: u32,
    /// New-file lines the region covers (0 for pure deletions).
    pub new_lines: u32,
    /// The changed lines in unified order (deletions, then additions).
    pub lines: Vec<HunkLine>,
}

/// Collects one structured hunk with absolute 1-based line numbers (T2).
pub fn collect_hunk(
    input: &gix::diff::blob::InternedInput<&[u8]>,
    before: std::ops::Range<u32>,
    after: std::ops::Range<u32>,
    out: &mut Vec<Hunk>,
) {
    let before_count =
        usize::try_from(before.end.saturating_sub(before.start)).unwrap_or(usize::MAX);
    let after_count = usize::try_from(after.end.saturating_sub(after.start)).unwrap_or(usize::MAX);
    let mut lines = Vec::new();
    for (offset, token) in input
        .before
        .iter()
        .enumerate()
        .skip(before.start as usize)
        .take(before_count)
    {
        lines.push(HunkLine {
            kind: "-".to_string(),
            old_number: u32::try_from(offset).unwrap_or(u32::MAX).saturating_add(1),
            new_number: 0,
            content: String::from_utf8_lossy(input.interner[*token]).into_owned(),
        });
    }
    for (offset, token) in input
        .after
        .iter()
        .enumerate()
        .skip(after.start as usize)
        .take(after_count)
    {
        lines.push(HunkLine {
            kind: "+".to_string(),
            old_number: 0,
            new_number: u32::try_from(offset).unwrap_or(u32::MAX).saturating_add(1),
            content: String::from_utf8_lossy(input.interner[*token]).into_owned(),
        });
    }
    out.push(Hunk {
        old_start: before.start.saturating_add(1),
        old_lines: u32::try_from(before_count).unwrap_or(u32::MAX),
        new_start: after.start.saturating_add(1),
        new_lines: u32::try_from(after_count).unwrap_or(u32::MAX),
        lines,
    });
}

/// Renders the unified text of one file from its hunks (T2).
pub fn render_unified(path: &str, hunks: &[Hunk]) -> String {
    use std::fmt::Write as _;
    if hunks.is_empty() {
        return String::new();
    }
    let mut text = format!("--- a/{path}\n+++ b/{path}\n");
    for hunk in hunks {
        // Rendering into an in-memory String cannot fail (M29 T2 rationale).
        let _ = writeln!(
            text,
            "@@ -{},{} +{},{} @@",
            hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
        );
        for line in &hunk.lines {
            let _ = writeln!(text, "{}{}", line.kind, line.content); // in-memory: infallible
        }
    }
    text
}
