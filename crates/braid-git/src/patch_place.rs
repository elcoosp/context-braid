//! The M141 T2 placement engine (`docs/milestones/M141.md`): fuzzy hunk
//! placement (context drift tolerance), the whitespace policy and the
//! ambiguity detection both the dry run and the apply share (A2).
//!
//! Split from the patch flow for the M1 A3 source-file budget. A hunk
//! that cannot be placed *deterministically* is refused with line
//! evidence (INV-15: honest state) — the engine never guesses between
//! candidates and never silently skips.

use crate::patch::{PatchHunk, PatchLineKind};

/// The outcome of one placement: the new content plus the warnings
/// (drift distance, whitespace normalization). The `Err` arm is the
/// precise conflict reason (A1).
pub(crate) type Placement = Result<(String, Vec<String>), String>;

/// Places a unified diff's hunks onto `base` (T2).
///
/// - Exact context match wins; inside the `fuzz` window a
///   whitespace-normalized match grades down with a warning.
/// - Multiple exact candidates, or multiple equally-distant fuzzy
///   candidates, are an ambiguity conflict (never a guess).
/// - Hunks apply in order with the cumulative offset tracked, so a
///   multi-hunk file stays consistent.
pub(crate) fn place_hunks(base: &str, hunks: &[PatchHunk], fuzz: usize) -> Placement {
    let mut working: Vec<String> = base.lines().map(str::to_string).collect();
    let mut warnings: Vec<String> = Vec::new();
    let mut offset: i64 = 0;
    for (index, hunk) in hunks.iter().enumerate() {
        // The sequence the hunk expects (context + deletions) and the
        // sequence it produces (context + additions).
        let find_seq: Vec<&str> = hunk
            .lines
            .iter()
            .filter(|line| line.kind != PatchLineKind::Add)
            .map(|line| line.text.as_str())
            .collect();
        let replacement: Vec<String> = hunk
            .lines
            .iter()
            .filter(|line| line.kind != PatchLineKind::Delete)
            .map(|line| line.text.clone())
            .collect();
        let label = format!("hunk {} (header line {})", index + 1, hunk.old_start);
        if find_seq.is_empty() {
            // A pure-addition hunk (a new file's `--- /dev/null` body):
            // insert at the header position without searching.
            let at = clamp_index(i64::from(hunk.old_start) + offset, working.len());
            let added = line_delta(&replacement, &find_seq);
            working.splice(at..at, replacement);
            offset += added;
            continue;
        }
        let target = i64::from(hunk.old_start) + offset;
        let candidates = find_candidates(&working, &find_seq, target, fuzz, false);
        let (at, mut placed_warnings) = match candidates.len() {
            1 => candidates.into_iter().next().map_or_else(
                || Err(format!("{label}: placement failed")),
                |(at, exact)| Ok((at, drift_warning(&label, target, at, exact))),
            ),
            0 => {
                // Nothing exact: the whitespace-tolerant fallback (T2
                // "whitespace policy").
                let fuzzy = find_candidates(&working, &find_seq, target, fuzz, true);
                match fuzzy.len() {
                    1 => fuzzy.into_iter().next().map_or_else(
                        || Err(format!("{label}: placement failed")),
                        |(at, _exact)| {
                            let mut w = drift_warning(&label, target, at, false);
                            w.push(format!("{label}: matched with whitespace normalization"));
                            Ok((at, w))
                        },
                    ),
                    0 => Err(format!(
                        "{label}: context not found near line {target} — expected {:?} … {:?}",
                        find_seq.first().unwrap_or(&""),
                        find_seq.last().unwrap_or(&"")
                    )),
                    _ => Err(ambiguity_reason(&label, &fuzzy)),
                }
            }
            _ => {
                // Two exact matches inside the window: which one is the
                // hunk's is not decidable from the patch alone.
                let exact: Vec<(usize, bool)> = candidates
                    .into_iter()
                    .filter(|(_at, exact)| *exact)
                    .collect();
                if exact.len() > 1 {
                    Err(ambiguity_reason(&label, &exact))
                } else {
                    Err(format!(
                        "{label}: context matches {} locations within the ±{fuzz} line window — placement would be ambiguous",
                        exact.len()
                    ))
                }
            }
        }?;
        let span = find_seq.len();
        offset += line_delta(&replacement, &find_seq);
        working.splice(at..at + span, replacement);
        warnings.append(&mut placed_warnings);
    }
    Ok((join_lines(&working), warnings))
}

/// Places one SEARCH/REPLACE block (T1/T2): an exact block match wins; a
/// whitespace-normalized match grades down; multiple matches are an
/// ambiguity conflict; none is a precise "drifted" conflict.
pub(crate) fn place_search_replace(base: &str, search: &str, replace: &str) -> Placement {
    let mut working: Vec<String> = base.lines().map(str::to_string).collect();
    let find_seq: Vec<&str> = block_lines(search);
    if find_seq.is_empty() {
        return Err("search block is empty — nothing to locate".to_string());
    }
    let replace_seq: Vec<String> = block_lines(replace).into_iter().map(String::from).collect();
    let target = 1i64; // block placement searches the whole file
    let candidates = find_candidates(&working, &find_seq, target, usize::MAX, false);
    let (at, warnings) = match candidates.len() {
        1 => candidates.into_iter().next().map_or_else(
            || Err("search block placement failed".to_string()),
            |(at, _)| Ok((at, Vec::new())),
        ),
        0 => {
            let fuzzy = find_candidates(&working, &find_seq, target, usize::MAX, true);
            match fuzzy.len() {
                1 => fuzzy.into_iter().next().map_or_else(
                    || Err("search block placement failed".to_string()),
                    |(at, _)| {
                        Ok((
                            at,
                            vec!["search block matched with whitespace normalization".to_string()],
                        ))
                    },
                ),
                0 => Err(format!(
                    "search block not found — the file has drifted from the response (search started {:?})",
                    find_seq.first().unwrap_or(&"")
                )),
                _ => Err(ambiguity_reason("search block", &fuzzy)),
            }
        }
        _ => Err(ambiguity_reason("search block", &candidates)),
    }?;
    let span = find_seq.len();
    working.splice(at..at + span, replace_seq);
    Ok((join_lines(&working), warnings))
}

/// The candidate starts `(position, exact)` of `seq` in `working`, at
/// most `fuzz` lines from the 1-based `target` position
/// (`usize::MAX` = anywhere), exact or whitespace-normalized.
fn find_candidates(
    working: &[String],
    seq: &[&str],
    target: i64,
    fuzz: usize,
    normalize: bool,
) -> Vec<(usize, bool)> {
    let mut out = Vec::new();
    if seq.is_empty() || working.is_empty() || seq.len() > working.len() {
        return out;
    }
    let norm = |line: &str| -> String {
        if normalize {
            line.trim().to_string()
        } else {
            line.to_string()
        }
    };
    let seq: Vec<String> = seq.iter().map(|line| norm(line)).collect();
    for start in 0..=(working.len() - seq.len()) {
        let position = i64::try_from(start).unwrap_or(i64::MAX).saturating_add(1);
        let distance = position.abs_diff(target);
        if fuzz != usize::MAX && distance > u64::try_from(fuzz).unwrap_or(u64::MAX) {
            continue;
        }
        let exact =
            !normalize && (0..seq.len()).all(|offset| working[start + offset] == seq[offset]);
        let matched = (0..seq.len()).all(|offset| norm(&working[start + offset]) == seq[offset]);
        if matched {
            out.push((start, exact));
        }
    }
    out
}

/// The drift warning when a hunk lands away from its header position
/// (T2: the drift is reported, never silent).
fn drift_warning(label: &str, target: i64, at: usize, exact: bool) -> Vec<String> {
    let position = i64::try_from(at).unwrap_or(i64::MAX).saturating_add(1);
    let distance = position.abs_diff(target);
    if exact && distance == 0 {
        return Vec::new();
    }
    vec![format!(
        "{label}: placed {} line(s) from its header position{}",
        distance,
        if exact { "" } else { " (fuzzy match)" }
    )]
}

/// The ambiguity conflict reason with the candidate lines (T2 "detection
/// of ambiguous matches"; A1 "precise conflict reports").
fn ambiguity_reason(label: &str, candidates: &[(usize, bool)]) -> String {
    let lines = candidates
        .iter()
        .map(|(at, _)| (at + 1).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let count = candidates.len();
    let plural = if count == 1 { "" } else { "s" };
    format!(
        "{label}: context matches {count} location(s) (line{plural} {lines}); placement would be ambiguous"
    )
}

/// The 1-based header position clamped onto the working file (pure-add
/// hunks).
fn clamp_index(position: i64, len: usize) -> usize {
    let len_i = i64::try_from(len).unwrap_or(i64::MAX);
    usize::try_from((position - 1).clamp(0, len_i)).unwrap_or(0)
}

/// The signed line delta one placement produces (the offset carry).
fn line_delta(replacement: &[String], replaced: &[&str]) -> i64 {
    let produced = i64::try_from(replacement.len()).unwrap_or(i64::MAX);
    let consumed = i64::try_from(replaced.len()).unwrap_or(i64::MAX);
    produced - consumed
}

/// Splits a block into its lines, dropping the join artifact's trailing
/// empty line.
fn block_lines(block: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = block.split('\n').collect();
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
}

/// Joins the working lines with the POSIX trailing newline.
fn join_lines(working: &[String]) -> String {
    if working.is_empty() {
        return String::new();
    }
    let mut out = working.join("\n");
    out.push('\n');
    out
}
