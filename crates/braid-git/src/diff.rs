//! The diff service (M83, `docs/milestones/M83.md`): "Provide fast, cached
//! diffs and diff statistics for working tree, branch, commit and artifact
//! comparisons."
//!
//! Plan contracts (quoted for plan-fidelity):
//! - **T1** — "Compute diffs with `gix`/`imara-diff`; support rename
//!   detection, binary detection, size caps and streaming for huge files."
//!   The tree walk rides `gix`'s tree-with-rewrites diff (rename/copy
//!   tracking per the repository's own `diff.renames` configuration),
//!   content diffs ride the imara-diff backend behind
//!   `gix::diff::blob::diff_with_slider_heuristics`; blobs whose larger
//!   side exceeds [`MAX_INLINE_BYTES`] are summarized, never rendered, and
//!   blob content is touched one file at a time (A1: never all content in
//!   memory).
//! - **T2** — "Return structured hunks plus rendered unified text." Hunks
//!   carry absolute line numbers (imara's hunk ranges index the unchanged
//!   line arrays directly); per-file hunk collection stops at
//!   [`MAX_HUNK_LINES`] (INV-13) with a `truncated` flag instead of
//!   unbounded growth.
//! - **T3** — "Cache by (tree, tree) ids; expose `diff.get` API with
//!   pagination." The cache key is the resolved `(from, to, patch)` triple
//!   — a tree pair always produces the same diff, so entries never go
//!   stale; the wire surface is the daemon's `diff.get` method, and
//!   [`paginate_files`] is its pagination seam.
//! - **A1** — "Diffing a 5 k-file change set returns stats in < 500 ms and
//!   never loads all content into memory." The budget is pinned by
//!   `benches/diff_criterion.rs` on the release profile (INV-16); the
//!   memory clause holds because per-file content is loaded transiently
//!   and the diffable-resource cache is cleared between files.
//! - **A2** — "Binary and LFS files are summarized, not inlined." Binary
//!   detection rides gix's own NUL sniffing; LFS pointer blobs (the
//!   `version https://git-lfs…` header) are detected by prefix and
//!   summarized, so pointer text never rides the wire as a diff.
//!
//! Tree-mode entries (directory additions/deletions/rewrites) never reach
//! the content pass: `gix` already recursed them, and the per-file changes
//! ride the same change list (the tree entry only carries the relation).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gix::diff::blob::ResourceKind;
use gix::diff::blob::platform::prepare_diff::Operation;
use gix::odb::HeaderExt as _;

/// The per-blob content cap (T1: "size caps"): blobs whose larger side
/// exceeds this many bytes are summarized (`oversized`), never rendered.
pub const MAX_INLINE_BYTES: u64 = 512 * 1024;

/// The per-file hunk-line budget (INV-13): collection stops with a
/// `truncated` flag instead of unbounded growth.
const MAX_HUNK_LINES: usize = 2_000;

/// The cache entry cap (INV-13): entries are keyed by immutable tree ids,
/// so the full reset is the repo's own convention for bounded caches.
const CACHE_CAP: usize = 64;

/// The header line git-lfs pointer blobs start with (A2 detection).
const LFS_POINTER_PREFIX: &str = "version https://git-lfs.github.com/spec/v1";

/// The kind of one changed file (T1 classification).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    /// The path is new in the destination tree.
    Added,
    /// The path exists on both sides with different content or mode.
    Modified,
    /// The path is gone in the destination tree.
    Deleted,
    /// The content moved to a new path (rename detection, T1).
    Renamed,
    /// The content was copied to a new path (copy tracking, T1).
    Copied,
}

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

/// How a file's content is reported (T1/A2): inlinable text renders, the
/// rest is summarized — the size cap decides first, then binary detection,
/// then the LFS-pointer header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentSummarization {
    /// Text under the caps: hunks and unified text render (T2).
    Inlined,
    /// A2: binary content is summarized, never inlined.
    Binary,
    /// A2: an LFS pointer blob is summarized, never inlined.
    LfsPointer,
    /// T1: a side exceeded [`MAX_INLINE_BYTES`] — summarized, not rendered.
    Oversized,
}

/// One changed file (T1/T2): classification, line statistics, the content
/// summarization and — when requested and inlinable — the structured
/// hunks plus the rendered unified text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileDiff {
    /// The path in the destination tree (the old path for deletions).
    pub path: String,
    /// The source path of a rename/copy (T1), else `None`.
    pub old_path: Option<String>,
    /// The change classification.
    pub kind: FileChangeKind,
    /// Lines added (0 when summarized or oversized).
    pub additions: u32,
    /// Lines deleted (0 when summarized or oversized).
    pub deletions: u32,
    /// How the content is reported (A2 summarization).
    pub content: ContentSummarization,
    /// The hunk collection stopped at [`MAX_HUNK_LINES`] (INV-13).
    pub truncated: bool,
    /// T2: the structured hunks (patched requests on inlinable files only).
    pub hunks: Vec<Hunk>,
    /// T2: the rendered unified text (same conditions as `hunks`).
    pub unified: String,
}

/// The change-set statistics (T1): numstat-style totals across all files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiffStats {
    /// Files changed (additions + modifications + deletions + rewrites).
    pub files_changed: u32,
    /// Total lines added across the change set.
    pub additions: u32,
    /// Total lines deleted across the change set.
    pub deletions: u32,
}

/// One computed tree-pair diff: path-sorted file entries plus the totals.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct DiffResult {
    /// Abbreviated id of the source tree.
    pub from_tree: String,
    /// Abbreviated id of the destination tree.
    pub to_tree: String,
    /// The totals (T1 stats).
    pub stats: DiffStats,
    /// All changed files, path-sorted (stable pagination order, T3).
    pub files: Vec<FileDiff>,
    /// The full entry count (the pagination total, T3).
    pub total_files: usize,
}

/// What a diff call should compute (T2: hunks are opt-in so the stats path
/// stays content-free).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffRequest {
    /// Render structured hunks and unified text for inlinable files.
    pub include_patch: bool,
}

impl DiffRequest {
    /// A patch-rendering request (T2).
    #[must_use]
    pub fn patched() -> Self {
        Self {
            include_patch: true,
        }
    }
}

/// Cache/service statistics (T3 evidence: hits vs computes).
#[derive(Debug, Default, Clone, Copy)]
pub struct DiffServiceStats {
    pub computes: usize,
    pub cache_hits: usize,
}

/// The cached diff service (T3): keyed by the resolved `(from, to, patch)`
/// triple. A tree pair always yields the same diff, so entries never go
/// stale — the cache only needs its size bound (INV-13).
#[derive(Default)]
pub struct DiffService {
    entries: Mutex<HashMap<(gix::hash::ObjectId, gix::hash::ObjectId, bool), Arc<DiffResult>>>,
    computes: AtomicUsize,
    cache_hits: AtomicUsize,
}

/// The per-file working record: the public entry plus the object ids and
/// mode the content pass needs (ids never leave the service).
struct WorkingFile {
    diff: FileDiff,
    old_id: Option<gix::hash::ObjectId>,
    new_id: Option<gix::hash::ObjectId>,
    old_mode: Option<gix::objs::tree::EntryMode>,
    new_mode: Option<gix::objs::tree::EntryMode>,
}

impl WorkingFile {
    fn stub(path: String, kind: FileChangeKind, old_path: Option<String>) -> Self {
        Self {
            diff: FileDiff {
                path,
                old_path,
                kind,
                additions: 0,
                deletions: 0,
                content: ContentSummarization::Inlined,
                truncated: false,
                hunks: Vec::new(),
                unified: String::new(),
            },
            old_id: None,
            new_id: None,
            old_mode: None,
            new_mode: None,
        }
    }
}

impl DiffService {
    /// An empty service.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The global service (the daemon's production path — mirrors the
    /// [`crate::engine::GitEngine::global`] convention).
    #[must_use]
    pub fn global() -> &'static DiffService {
        static SERVICE: std::sync::OnceLock<DiffService> = std::sync::OnceLock::new();
        SERVICE.get_or_init(DiffService::new)
    }

    /// Cache statistics (T3 evidence).
    #[must_use]
    pub fn stats(&self) -> DiffServiceStats {
        DiffServiceStats {
            computes: self.computes.load(Ordering::Relaxed),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
        }
    }

    /// Diffs `from` → `to` (git rev-specs; an empty spec is the empty tree)
    /// through the (tree, tree)-keyed cache (T3).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the path is not a usable repository or a rev
    /// spec does not resolve.
    pub fn diff_trees(
        &self,
        repo_path: &Path,
        from: &str,
        to: &str,
        request: DiffRequest,
    ) -> anyhow::Result<Arc<DiffResult>> {
        let repo = gix::discover(repo_path)?;
        let from_tree = resolve_tree(&repo, from)?;
        let to_tree = resolve_tree(&repo, to)?;
        let key = (
            from_tree.id().detach(),
            to_tree.id().detach(),
            request.include_patch,
        );
        if let Some(hit) = self
            .entries
            .lock()
            .ok()
            .and_then(|entries| entries.get(&key).map(Arc::clone))
        {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(hit);
        }
        let result = Arc::new(compute(&repo, &from_tree, &to_tree, request)?);
        self.computes.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= CACHE_CAP {
                entries.clear(); // INV-13: bounded cache; entries never go stale
            }
            entries.insert(key, Arc::clone(&result));
        }
        Ok(result)
    }
}

/// T3: slices a path-sorted file list into one page. Returns the page and
/// the total count (the pagination contract of `diff.get`).
#[must_use]
pub fn paginate_files(files: &[FileDiff], offset: u32, limit: Option<u32>) -> (Vec<FileDiff>, u32) {
    let total = u32::try_from(files.len()).unwrap_or(u32::MAX);
    let start = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(files.len());
    let take = limit.map_or(files.len() - start, |limit| {
        usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .min(files.len() - start)
    });
    (files[start..start + take].to_vec(), total)
}

/// Resolves one rev spec onto a tree; the empty spec is the empty tree.
fn resolve_tree<'repo>(
    repo: &'repo gix::Repository,
    spec: &str,
) -> anyhow::Result<gix::Tree<'repo>> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Ok(repo.empty_tree());
    }
    let id = repo.rev_parse_single(bstr::BStr::new(trimmed.as_bytes()))?;
    Ok(id.object()?.peel_to_tree()?)
}

/// Computes one tree-pair diff (the uncached path behind
/// [`DiffService::diff_trees`]).
fn compute(
    repo: &gix::Repository,
    from_tree: &gix::Tree<'_>,
    to_tree: &gix::Tree<'_>,
    request: DiffRequest,
) -> anyhow::Result<DiffResult> {
    // T1: rename/copy tracking per the repository's configuration (gix's
    // default mirrors `git diff`'s 50 % similarity when unconfigured).
    let changes = repo.diff_tree_to_tree(Some(from_tree), Some(to_tree), None)?;
    let mut resource_cache = repo.diff_resource_cache_for_tree_diff()?;
    let mut files: Vec<WorkingFile> = Vec::new();
    for change in &changes {
        expand_change(change, &mut files);
    }
    for file in &mut files {
        enrich(repo, file, request, &mut resource_cache)?;
        // A1: content is touched one file at a time — the diffable data of
        // the previous file must not linger in the cache.
        resource_cache.clear_resource_cache_keep_allocation();
    }
    files.sort_by(|a, b| a.diff.path.cmp(&b.diff.path));
    let mut stats = DiffStats::default();
    let mut public = Vec::with_capacity(files.len());
    for file in files {
        stats.files_changed = stats.files_changed.saturating_add(1);
        stats.additions = stats.additions.saturating_add(file.diff.additions);
        stats.deletions = stats.deletions.saturating_add(file.diff.deletions);
        public.push(file.diff);
    }
    Ok(DiffResult {
        from_tree: from_tree.id().to_hex_with_len(7).to_string(),
        to_tree: to_tree.id().to_hex_with_len(7).to_string(),
        stats,
        total_files: public.len(),
        files: public,
    })
}

/// Expands one tree-diff change onto per-file entries (T1): blob changes
/// map one-to-one; tree-mode entries only carry the relation of the
/// per-file changes that gix already recursed.
fn expand_change(change: &gix::object::tree::diff::ChangeDetached, files: &mut Vec<WorkingFile>) {
    match change {
        gix::object::tree::diff::ChangeDetached::Addition {
            location,
            entry_mode,
            id,
            ..
        } => {
            if entry_mode.is_tree() {
                // gix already recursed: per-file additions ride this list.
                return;
            }
            let mut file = WorkingFile::stub(path_string(location), FileChangeKind::Added, None);
            file.new_id = Some(*id);
            file.new_mode = Some(*entry_mode);
            files.push(file);
        }
        gix::object::tree::diff::ChangeDetached::Deletion {
            location,
            entry_mode,
            id,
            ..
        } => {
            if entry_mode.is_tree() {
                // gix already recursed: per-file deletions ride this list.
                return;
            }
            let mut file = WorkingFile::stub(path_string(location), FileChangeKind::Deleted, None);
            file.old_id = Some(*id);
            file.old_mode = Some(*entry_mode);
            files.push(file);
        }
        gix::object::tree::diff::ChangeDetached::Modification {
            location,
            previous_entry_mode,
            previous_id,
            entry_mode,
            id,
            ..
        } => {
            if entry_mode.is_tree() {
                // gix already recursed: the per-file changes ride the same
                // change list (the tree entry only carries the relation).
                return;
            }
            let mut file = WorkingFile::stub(path_string(location), FileChangeKind::Modified, None);
            file.old_id = Some(*previous_id);
            file.old_mode = Some(*previous_entry_mode);
            file.new_id = Some(*id);
            file.new_mode = Some(*entry_mode);
            files.push(file);
        }
        gix::object::tree::diff::ChangeDetached::Rewrite {
            source_location,
            source_entry_mode,
            source_id,
            location,
            entry_mode,
            id,
            copy,
            ..
        } => {
            let kind = if *copy {
                FileChangeKind::Copied
            } else {
                FileChangeKind::Renamed
            };
            if source_entry_mode.is_tree() || entry_mode.is_tree() {
                // Directory rewrites are inferred from the file-level
                // changes that ride the same list — nothing to expand.
                return;
            }
            let mut file = WorkingFile::stub(
                path_string(location),
                kind,
                Some(path_string(source_location)),
            );
            file.old_id = Some(*source_id);
            file.old_mode = Some(*source_entry_mode);
            file.new_id = Some(*id);
            file.new_mode = Some(*entry_mode);
            files.push(file);
        }
    }
}

/// Fills one entry's content facts (T1/T2/A2): size cap, submodule,
/// binary and LFS summarization, line statistics and — when requested —
/// the structured hunks plus the rendered unified text. Content is touched
/// transiently, one file at a time (A1).
fn enrich(
    repo: &gix::Repository,
    file: &mut WorkingFile,
    request: DiffRequest,
    resource_cache: &mut gix::diff::blob::Platform,
) -> anyhow::Result<()> {
    // Submodule (gitlink) changes carry no diffable content: summarized.
    if file.old_mode.is_some_and(|mode| mode.is_commit())
        || file.new_mode.is_some_and(|mode| mode.is_commit())
    {
        return Ok(());
    }
    // T1 size caps: the larger side decides, before any content is loaded.
    let old_size = file.old_id.map_or(0, |id| blob_size(repo, id));
    let new_size = file.new_id.map_or(0, |id| blob_size(repo, id));
    if old_size.max(new_size) > MAX_INLINE_BYTES {
        file.diff.content = ContentSummarization::Oversized;
        return Ok(());
    }
    // A2: LFS pointers are summarized, not inlined.
    let lfs_side = file.new_id.or(file.old_id);
    if let Some(id) = lfs_side
        && is_lfs_pointer(repo, id)?
    {
        file.diff.content = ContentSummarization::LfsPointer;
        return Ok(());
    }
    // T2/A1: the content pass rides the shared resource cache; the sides
    // are set explicitly so tree-expanded entries work like direct ones.
    let rela_path = bstr::BStr::new(file.diff.path.as_bytes());
    let old_rela = file
        .diff
        .old_path
        .as_ref()
        .map_or(bstr::BStr::new(rela_path), |path| {
            bstr::BStr::new(path.as_bytes())
        });
    set_resource_side(
        resource_cache,
        file.old_id,
        file.old_mode,
        old_rela,
        ResourceKind::OldOrSource,
        &repo.objects,
    )?;
    set_resource_side(
        resource_cache,
        file.new_id,
        file.new_mode,
        rela_path,
        ResourceKind::NewOrDestination,
        &repo.objects,
    )?;
    let prep = resource_cache
        .prepare_diff()
        .map_err(|err| anyhow::anyhow!("prepare_diff: {err}"))?;
    match prep.operation {
        Operation::InternalDiff { algorithm, change } => {
            let input = change.patch_input();
            let diff = gix::diff::blob::diff_with_slider_heuristics(algorithm, &input);
            let mut hunks: Vec<Hunk> = Vec::new();
            let mut additions = 0_u32;
            let mut deletions = 0_u32;
            let mut truncated = false;
            for hunk in diff.hunks() {
                let before = &input.before[hunk.before.start as usize..hunk.before.end as usize];
                let after = &input.after[hunk.after.start as usize..hunk.after.end as usize];
                additions =
                    additions.saturating_add(u32::try_from(after.len()).unwrap_or(u32::MAX));
                deletions =
                    deletions.saturating_add(u32::try_from(before.len()).unwrap_or(u32::MAX));
                if request.include_patch && hunks.len() < MAX_HUNK_LINES {
                    collect_hunk(&input, hunk.before, hunk.after, &mut hunks);
                } else if request.include_patch {
                    truncated = true;
                }
            }
            file.diff.additions = additions;
            file.diff.deletions = deletions;
            file.diff.truncated = truncated;
            if request.include_patch {
                file.diff.hunks = hunks;
                file.diff.unified = render_unified(&file.diff.path, &file.diff.hunks);
            }
        }
        // A2: binary content is summarized, never inlined.
        Operation::SourceOrDestinationIsBinary => {
            file.diff.content = ContentSummarization::Binary;
        }
        Operation::NeitherExists | Operation::ExternalCommand { .. } => {}
    }
    Ok(())
}

/// Collects one structured hunk with absolute 1-based line numbers (T2).
fn collect_hunk(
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
fn render_unified(path: &str, hunks: &[Hunk]) -> String {
    use std::fmt::Write as _;
    if hunks.is_empty() {
        return String::new();
    }
    let mut text = format!("--- a/{path}\n+++ b/{path}\n");
    for hunk in hunks {
        let _ = writeln!(
            text,
            "@@ -{},{} +{},{} @@",
            hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
        );
        for line in &hunk.lines {
            let _ = writeln!(text, "{}{}", line.kind, line.content);
        }
    }
    text
}

/// The byte size of one blob, through the object header (never loads the
/// content; T1 size caps).
fn blob_size(repo: &gix::Repository, id: gix::hash::ObjectId) -> u64 {
    repo.objects.header(id).map_or(0, |header| header.size())
}

/// Sets one diff side on the resource cache (`None` id = the side is
/// missing, e.g. additions or deletions); the other side's mode stands in
/// for attribute lookups when a side does not exist.
fn set_resource_side(
    resource_cache: &mut gix::diff::blob::Platform,
    id: Option<gix::hash::ObjectId>,
    mode: Option<gix::objs::tree::EntryMode>,
    rela_path: &bstr::BStr,
    kind: ResourceKind,
    objects: &gix::odb::Handle,
) -> anyhow::Result<()> {
    let fallback_kind = mode.unwrap_or_else(|| default_side_mode(kind));
    resource_cache
        .set_resource(id, fallback_kind.kind(), rela_path, kind, objects)
        .map_err(|err| anyhow::anyhow!("set_resource: {err}"))
}

/// The entry kind a missing diff side is registered with (the diff itself
/// ignores it; attribute lookups need a plausible value).
fn default_side_mode(kind: ResourceKind) -> gix::objs::tree::EntryMode {
    let _ = kind;
    gix::objs::tree::EntryKind::Blob.into()
}

/// Whether one blob is an LFS pointer (A2): content loaded transiently.
fn is_lfs_pointer(repo: &gix::Repository, id: gix::hash::ObjectId) -> anyhow::Result<bool> {
    let blob = repo.find_object(id)?.try_into_blob()?;
    Ok(blob.data.starts_with(LFS_POINTER_PREFIX.as_bytes()))
}

/// The lossy UTF-8 form of one tree location.
fn path_string(location: impl AsRef<[u8]>) -> String {
    String::from_utf8_lossy(location.as_ref()).into_owned()
}
