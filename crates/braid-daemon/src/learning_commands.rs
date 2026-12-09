//! The M70 corrections + local-learning appliers
//! (`docs/milestones/M70.md`): pure over the daemon state, they return
//! the durable mirror ops the effects executor batches (the M71
//! project-group seam shape). Mechanical M1 A3 split from `commands.rs`
//! (the source-file budget); the public paths run through
//! `commands::{apply_correction, ...}`.

use crate::state::DaemonState;
use braid_store::WriteOp;

// ---------------------------------------------------------------------------
// M70 (`docs/milestones/M70.md`): the corrections + local-learning appliers.
// Pure over the daemon state, they return the durable mirror ops the
// effects executor batches (the M71 project-group seam shape).

/// INV-13: the correction table is bounded — the oldest correction (by
/// update stamp) is dropped first when the cap is exceeded.
pub const CORRECTIONS_CAP: usize = 512;

/// The alias tokens a correction feeds (M70 T2): whole-word tokens of the
/// live evidence (title/url, lowercased, ≥ 4 chars) that name the repo by
/// a prefix relation to the repo's path leaf — the "product name vs repo
/// name" case (`billflow` ↔ `billflow-api`). Deterministic and capped.
#[must_use]
pub fn alias_tokens_for(title: &str, url: &str, repo: &str) -> Vec<String> {
    let leaf = repo.rsplit('/').next().unwrap_or(repo).to_lowercase();
    if leaf.len() < 4 {
        return Vec::new();
    }
    let mut tokens: Vec<String> = Vec::new();
    for token in format!("{title} {url}")
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 4)
        .map(str::to_lowercase)
    {
        if (token == leaf || leaf.starts_with(&token)) && !tokens.contains(&token) {
            tokens.push(token);
        }
        if tokens.len() >= 4 {
            break;
        }
    }
    tokens
}

/// M70 T1/T2: applies one user correction — the newest action wins per
/// `(platform, conversation_id)` — and, when the conversation is live,
/// feeds the title/url tokens as alias feedback (pin → positive, "not
/// repo X" → negative). Returns the applied correction and the durable
/// mirror ops (the correction row plus one alias row per learned token).
///
/// # Errors
///
/// Returns the coded `E3003` string when the platform or conversation id
/// is empty (the M0 validation convention).
pub fn apply_correction(
    st: &mut DaemonState,
    platform: &str,
    conversation_id: &str,
    action: braid_model::corrections::CorrectionAction,
) -> Result<(braid_model::corrections::MatchCorrection, Vec<WriteOp>), String> {
    if platform.trim().is_empty() || conversation_id.trim().is_empty() {
        return Err("E3003: platform and conversation_id are required".to_string());
    }
    let now = st.platform.clock.now_millis();
    let key = braid_model::corrections::ConversationKey {
        platform: platform.to_string(),
        conversation_id: conversation_id.to_string(),
    };
    let correction = braid_model::corrections::MatchCorrection {
        key: key.clone(),
        action,
        updated_ms: now,
    };
    st.corrections.remember(correction.clone());
    // INV-13: the oldest correction leaves first when the cap is exceeded.
    let mut ops = Vec::with_capacity(4);
    while st.corrections.len() > CORRECTIONS_CAP
        && let Some(oldest) = st
            .corrections
            .iter()
            .min_by_key(|row| row.updated_ms)
            .cloned()
    {
        st.corrections.remove(&oldest.key);
        ops.push(WriteOp::ForgetCorrection {
            platform: oldest.key.platform.clone(),
            conversation_id: oldest.key.conversation_id.clone(),
        });
    }

    let action_json = serde_json::to_string(&correction.action)
        .map_err(|err| format!("E4001: serializing the correction failed: {err}"))?;
    ops.push(WriteOp::RememberCorrection {
        correction: braid_store::StoredCorrection {
            platform: platform.to_string(),
            conversation_id: conversation_id.to_string(),
            action: action_json,
            updated_ms: now,
        },
    });

    // T2: the alias feed from the live evidence — the title/url tokens
    // that name the corrected repo learn from this correction.
    // Pin and "not repo X" both name the repo the alias learns about;
    // Ignore feeds nothing (T2).
    let repo = match &correction.action {
        braid_model::corrections::CorrectionAction::Pin { repo }
        | braid_model::corrections::CorrectionAction::Never { repo } => Some(repo.clone()),
        braid_model::corrections::CorrectionAction::Ignore => None,
    };
    if let Some(repo) = repo {
        let positive = matches!(
            correction.action,
            braid_model::corrections::CorrectionAction::Pin { .. }
        );
        let evidence = st
            .tabs
            .values()
            .find(|(tab, _)| {
                braid_model::corrections::ConversationKey::for_tab(
                    &tab.browser,
                    tab.conversation_id.as_deref(),
                    &tab.url,
                ) == correction.key
            })
            .map(|(tab, _)| (tab.title.clone(), tab.url.clone()));
        if let Some((title, url)) = evidence {
            for token in alias_tokens_for(&title, &url, &repo) {
                st.learned_aliases
                    .apply_feedback(&token, &repo, positive, now);
                if let Some(entry) = st.learned_aliases.lookup(&token).cloned() {
                    ops.push(WriteOp::RememberAlias {
                        alias: braid_store::StoredAlias {
                            alias: entry.alias,
                            repo: entry.repo,
                            weight: entry.weight,
                            updated_ms: entry.updated_ms,
                        },
                    });
                }
            }
        }
    }
    Ok((correction, ops))
}

/// M70 T1: drops one conversation's correction (the unpin action);
/// `Ok(false)` when the conversation was never corrected.
///
/// # Errors
///
/// Returns the coded `E3003` string when the platform or conversation id
/// is empty (the M0 validation convention).
pub fn apply_correction_remove(
    st: &mut DaemonState,
    platform: &str,
    conversation_id: &str,
) -> Result<(bool, Vec<WriteOp>), String> {
    if platform.trim().is_empty() || conversation_id.trim().is_empty() {
        return Err("E3003: platform and conversation_id are required".to_string());
    }
    let key = braid_model::corrections::ConversationKey {
        platform: platform.to_string(),
        conversation_id: conversation_id.to_string(),
    };
    let removed = st.corrections.remove(&key).is_some();
    let ops = if removed {
        vec![WriteOp::ForgetCorrection {
            platform: platform.to_string(),
            conversation_id: conversation_id.to_string(),
        }]
    } else {
        Vec::new()
    };
    Ok((removed, ops))
}

/// M70 T2: deletes one learned alias (the settings "show learned aliases
/// with delete"); `Ok(false)` when the token was never learned.
///
/// # Errors
///
/// Returns the coded `E3003` string when the alias is empty (the M0
/// validation convention).
pub fn apply_alias_remove(
    st: &mut DaemonState,
    alias: &str,
) -> Result<(bool, Vec<WriteOp>), String> {
    if alias.trim().is_empty() {
        return Err("E3003: alias is required".to_string());
    }
    let removed = st.learned_aliases.remove(alias).is_some();
    let ops = if removed {
        vec![WriteOp::DeleteAlias {
            alias: alias.to_string(),
        }]
    } else {
        Vec::new()
    };
    Ok((removed, ops))
}

/// M70 T3: reset-learning — drops every correction and alias, returns the
/// per-family counts and the durable clear ops (only the families that
/// held rows are cleared).
pub fn apply_learning_reset(st: &mut DaemonState) -> (usize, usize, Vec<WriteOp>) {
    let mut ops = Vec::with_capacity(2);
    let corrections = st.corrections.clear();
    if corrections > 0 {
        ops.push(WriteOp::ClearCorrections);
    }
    let aliases = st.learned_aliases.clear();
    if aliases > 0 {
        ops.push(WriteOp::ClearAliases);
    }
    (corrections, aliases, ops)
}

/// M70 T3/A3: serializes the learning state (and the M71 project groups)
/// into the local export document — no network type anywhere in the
/// surface (INV-08).
#[must_use]
pub fn learning_export(st: &DaemonState) -> String {
    braid_model::corrections::export_learning(
        &st.corrections,
        &st.learned_aliases,
        &st.project_directory,
    )
}

/// M70 T3: imports an export document into the live tables (merge: the
/// newest action wins per conversation, the authoritative alias weights
/// land as written, project groups upsert) and returns the per-family
/// counts plus the durable mirror ops.
///
/// # Errors
///
/// Returns the coded `E3003` string when the document is not a valid
/// learning export.
pub fn apply_learning_import(
    st: &mut DaemonState,
    document: &str,
) -> Result<(usize, usize, usize), String> {
    let (corrections, aliases, projects) = braid_model::corrections::import_learning(document)
        .map_err(|err| format!("E3003: the document is not a learning export: {err}"))?;
    let now = st.platform.clock.now_millis();
    let mut ops: Vec<WriteOp> = Vec::new();
    let mut correction_count = 0;
    for correction in corrections.iter().cloned() {
        st.corrections.remember(correction.clone());
        let action_json = serde_json::to_string(&correction.action)
            .map_err(|err| format!("E4001: serializing the correction failed: {err}"))?;
        ops.push(WriteOp::RememberCorrection {
            correction: braid_store::StoredCorrection {
                platform: correction.key.platform,
                conversation_id: correction.key.conversation_id,
                action: action_json,
                updated_ms: correction.updated_ms.max(now),
            },
        });
        correction_count += 1;
    }
    let mut alias_count = 0;
    for entry in aliases.entries().cloned() {
        ops.push(WriteOp::RememberAlias {
            alias: braid_store::StoredAlias {
                alias: entry.alias.clone(),
                repo: entry.repo.clone(),
                weight: entry.weight,
                updated_ms: entry.updated_ms,
            },
        });
        st.learned_aliases.insert(entry);
        alias_count += 1;
    }
    let mut project_count = 0;
    for group in projects.iter().cloned() {
        let document = serde_json::to_string(&group)
            .map_err(|err| format!("E4001: serializing the project group failed: {err}"))?;
        let name = group.name.clone();
        if st.project_directory.upsert(group).is_ok() {
            ops.push(WriteOp::SetProjectGroup {
                group: braid_store::StoredProjectGroup {
                    name,
                    document,
                    updated_ms: now,
                },
            });
            project_count += 1;
        }
    }
    Ok((correction_count, alias_count, project_count))
}
