//! The change-set input builder of the M84 drafting seam
//! (`docs/milestones/M84.md` T3): "Provide editable draft UI and CLI
//! `braid commit-msg`" — the CLI's default input is what the index and
//! the worktree carry ("what am I about to commit").
//!
//! Split out of [`crate::draft`] for the M1 A3 source-file budget;
//! re-exported from [`crate::draft`]. The walk is INV-13-bounded and the
//! line counts are reported honestly as zero here — the tree-pair path
//! ([`crate::diff::DiffService`]) is the numstat source.

use std::collections::BTreeMap;
use std::path::Path;

use crate::diff::FileChangeKind;

use crate::draft::{DraftFileChange, DraftInput, MAX_DRAFT_FILES};

/// Builds a [`DraftInput`] from the repository's staged and working-tree
/// state (T3's CLI default: "what am I about to commit"). Staged entries
/// (index vs `HEAD` tree) ride first; unstaged modifications and untracked
/// files follow. Line counts are reported honestly as 0 here — the
/// tree-pair path ([`crate::diff::DiffService`]) is the numstat source.
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable non-bare repository.
pub fn working_changes(repo_path: &Path) -> anyhow::Result<DraftInput> {
    let repo = gix::discover(repo_path)?;
    if repo.is_bare() {
        anyhow::bail!("bare repositories carry no worktree state");
    }
    let branch = repo.head_name().ok().flatten().map_or_else(
        || {
            repo.head_id()
                .ok()
                .map_or_else(String::new, |id| id.to_hex_with_len(7).to_string())
        },
        |name| name.shorten().to_string(),
    );
    let head = head_tree_entries(&repo);
    let mut files: Vec<DraftFileChange> = Vec::new();
    if let Ok(index) = repo.index() {
        let file = &*index;
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for entry in file.entries() {
            if entry.stage() != gix::index::entry::Stage::Unconflicted
                || files.len() >= MAX_DRAFT_FILES
            {
                continue;
            }
            let path = entry.path(file).to_string();
            seen.insert(path.clone());
            match head.get(&path) {
                Some(head_oid) => {
                    if *head_oid != entry.id {
                        files.push(DraftFileChange {
                            path,
                            kind: FileChangeKind::Modified,
                        });
                    }
                }
                None => files.push(DraftFileChange {
                    path,
                    kind: FileChangeKind::Added,
                }),
            }
        }
        for head_path in head.keys() {
            if !seen.contains(head_path) && files.len() < MAX_DRAFT_FILES {
                files.push(DraftFileChange {
                    path: head_path.clone(),
                    kind: FileChangeKind::Deleted,
                });
            }
        }
    }
    // Unstaged modifications and untracked files (bounded walk, INV-13).
    if let Ok(platform) = repo.status(gix::progress::Discard)
        && let Ok(iter) = platform.into_index_worktree_iter(Vec::new())
    {
        for item in iter.flatten() {
            if files.len() >= MAX_DRAFT_FILES {
                break;
            }
            match item {
                gix::status::index_worktree::Item::Modification {
                    rela_path, status, ..
                } => match status {
                    gix::status::plumbing::index_as_worktree::EntryStatus::IntentToAdd
                    | gix::status::plumbing::index_as_worktree::EntryStatus::Change(_) => {
                        let path = String::from_utf8_lossy(&rela_path).into_owned();
                        if !files.iter().any(|file| file.path == path) {
                            files.push(DraftFileChange {
                                path,
                                kind: FileChangeKind::Modified,
                            });
                        }
                    }
                    _ => {}
                },
                gix::status::index_worktree::Item::DirectoryContents { entry, .. } => {
                    if entry.status == gix::dir::entry::Status::Untracked {
                        let path = String::from_utf8_lossy(&entry.rela_path).into_owned();
                        if !files.iter().any(|file| file.path == path) {
                            files.push(DraftFileChange {
                                path,
                                kind: FileChangeKind::Added,
                            });
                        }
                    }
                }
                gix::status::index_worktree::Item::Rewrite { .. } => {}
            }
        }
    }
    let cfg = braid_model::issues::IssueLinkConfig::default();
    let issues = braid_model::issues::parse_issue_keys(&branch, &cfg);
    Ok(DraftInput {
        branch,
        issues,
        files,
        additions: 0,
        deletions: 0,
    })
}

/// Flattens the `HEAD` tree into `path → blob id` (bounded walk, INV-13).
fn head_tree_entries(repo: &gix::Repository) -> BTreeMap<String, gix::ObjectId> {
    const WALK_BUDGET: usize = 20_000;
    let mut map = BTreeMap::new();
    let Ok(tree_id) = repo
        .head_commit()
        .and_then(|commit| commit.tree_id().map(gix::Id::detach))
    else {
        return map;
    };
    let mut budget = WALK_BUDGET;
    let mut queue: Vec<(String, gix::ObjectId)> = vec![(String::new(), tree_id)];
    while let Some((prefix, tree_id)) = queue.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        let Ok(tree) = repo
            .find_object(tree_id)
            .and_then(gix::Object::try_into_tree)
        else {
            continue;
        };
        for entry in tree.iter().flatten() {
            let name = String::from_utf8_lossy(entry.filename()).into_owned();
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if entry.mode().is_tree() {
                queue.push((path, gix::ObjectId::from(entry.id())));
            } else {
                map.insert(path, gix::ObjectId::from(entry.id()));
            }
        }
    }
    map
}
