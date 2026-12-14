//! M148 — Response parsing and Apply last response
//! (`docs/milestones/M148.md`): the bridge between the extension's
//! sanitized last-response blocks and the M141 patch seam.
//!
//! Plan lines pinned here (quoted for plan-fidelity):
//!
//! > **T2.** "Normalize path hints and block ordering; mark commands
//! > separately (never executed automatically)."
//! > **T3.** "Provide `Apply last response` command wired to M141."
//!
//! The extension extracts blocks `{kind, language, path_hint, text}` from
//! the last assistant message (T1, `packages/extension/src/core/
//! last_response.ts`) and ships them as JSON. This module parses that
//! document with bounds (INV-13), normalizes path hints with the exact
//! contract the extension side tests pin, and renders only the actionable
//! blocks into path-annotated code fences — the ` ```lang path ` grammar
//! [`crate::patch`]'s `parse_fence` already accepts. Command blocks are
//! data, never actions: they are counted and skipped, and their text
//! never enters the patch document (T2).
//!
//! Block ordering (T2) is the caller's document order: the plan keeps the
//! input order verbatim, so the rendered fences apply in the order the
//! assistant presented them.

use anyhow::{Result, bail};
use serde::Deserialize;

/// The M148 response-block caps (INV-13; mirrors the extension's
/// `LAST_RESPONSE_LIMITS`).
pub const MAX_RESPONSE_BLOCKS: usize = 32;
/// The per-block text cap in bytes (INV-13).
pub const MAX_BLOCK_BYTES: usize = 16_384;
/// The path-hint cap in bytes (INV-13; the extension rejects beyond 512).
pub const MAX_HINT_BYTES: usize = 512;

/// The sanitized block kinds the extension reports (T1/T2). Commands are
/// marked separately and never executed — the patch plan skips them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseBlockKind {
    /// File content the assistant produced.
    Code,
    /// A shell command — data only; the apply command refuses to run it.
    Command,
}

/// One sanitized last-response block, exactly the wire shape the plan
/// pins: `{kind, language, path_hint, text}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ResponseBlock {
    /// Code or command (T2: commands are marked separately).
    pub kind: ResponseBlockKind,
    /// The fence language token, lower-case, when the DOM declared one.
    pub language: Option<String>,
    /// The normalized relative path hint; `None` when unusable (T2).
    pub path_hint: Option<String>,
    /// The sanitized block text (the extension strips control characters).
    pub text: String,
}

/// The outcome of planning the patch text (the honest counts the CLI
/// reports alongside the M141 render).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponsePatchPlan {
    /// The rendered patch text (path-annotated fences only).
    pub patch_text: String,
    /// Blocks that produced a fence (hinted code blocks).
    pub applied_blocks: usize,
    /// Command blocks skipped (never executed, T2).
    pub skipped_commands: usize,
    /// Code blocks skipped for a missing path hint.
    pub skipped_hintless: usize,
}

/// Normalizes a raw path hint with the extension-side contract (T2):
/// quotes/decorations stripped, backslashes folded to forward slashes,
/// absolute paths / drive letters / `..` traversal / oversized hints
/// refused. The hint stays a *hint* — the M141 apply pipeline re-checks
/// the path it resolves against ([`crate::apply::normalize_entry_path`]).
#[must_use]
pub fn normalize_path_hint(raw: &str) -> Option<String> {
    let mut hint: String = raw
        .chars()
        .filter(|c| {
            let code = *c as u32;
            (code >= 32 && !(127..=159).contains(&code)) || *c == '\t' || *c == '\n'
        })
        .collect();
    let trimmed = hint.trim().to_string();
    hint = trimmed;
    // Decorations: surrounding quotes, bold markers, trailing colons. A
    // path never legitimately starts or ends with these.
    loop {
        let before = hint.clone();
        hint = hint
            .trim_start_matches(['"', '\'', '`', '*'])
            .trim_end_matches(['"', '\'', '`', '*'])
            .trim_end_matches(':')
            .to_string();
        if hint == before {
            break;
        }
    }
    if hint.is_empty() || hint.len() > MAX_HINT_BYTES {
        return None;
    }
    let hint = hint.replace('\\', "/");
    // Absolute paths and Windows drive letters stay hints on no side.
    if hint.starts_with('/') {
        return None;
    }
    let drive_like = hint
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic())
        && hint.as_bytes().get(1) == Some(&b':');
    if drive_like {
        return None;
    }
    if hint.split('/').any(|segment| segment == "..") {
        return None;
    }
    Some(hint)
}

/// Parses the sanitized blocks document the extension exports (T3's
/// input; A2: the user saved it explicitly). Bounded per INV-13 — an
/// oversized or malformed document is refused with a coded message.
///
/// # Errors
///
/// [`anyhow::Error`] when the JSON is malformed, a kind is unknown, or a
/// bound (block count, block bytes, hint bytes) is exceeded (`E3004`).
pub fn parse_blocks_json(json: &str) -> Result<Vec<ResponseBlock>> {
    if json.len() > MAX_RESPONSE_BLOCKS.saturating_mul(MAX_BLOCK_BYTES) {
        bail!(
            "E3004: the blocks document exceeds {} bytes",
            MAX_RESPONSE_BLOCKS * MAX_BLOCK_BYTES
        );
    }
    let raw: Vec<ResponseBlock> = serde_json::from_str(json).map_err(|error| {
        anyhow::anyhow!("E3004: the blocks document is not valid JSON: {error}")
    })?;
    if raw.len() > MAX_RESPONSE_BLOCKS {
        bail!(
            "E3004: the blocks document carries {} blocks over the {} cap",
            raw.len(),
            MAX_RESPONSE_BLOCKS
        );
    }
    for block in &raw {
        let text_len = block.text.len();
        if text_len > MAX_BLOCK_BYTES {
            bail!(
                "E3004: a response block is {text_len} bytes over the {MAX_BLOCK_BYTES}-byte cap"
            );
        }
        if let Some(hint) = &block.path_hint
            && hint.len() > MAX_HINT_BYTES
        {
            bail!(
                "E3004: a path hint is {} bytes over the {MAX_HINT_BYTES}-byte cap",
                hint.len()
            );
        }
    }
    Ok(raw)
}

/// Plans the patch text from the blocks (T2/T3): hinted code blocks
/// render as ` ```lang path ` fences — the grammar [`crate::patch`]'s
/// `parse_fence` resolves with [`PatchConfidence::Medium`] — while
/// command blocks (never executed) and hint-less blocks are counted and
/// skipped. Input order is preserved verbatim (T2 block ordering).
#[must_use]
pub fn plan_patch_text(blocks: &[ResponseBlock]) -> ResponsePatchPlan {
    let mut patch_text = String::new();
    let mut applied_blocks = 0usize;
    let mut skipped_commands = 0usize;
    let mut skipped_hintless = 0usize;
    for block in blocks {
        match block.kind {
            // T2: commands are data, never actions — their text never
            // enters the patch document.
            ResponseBlockKind::Command => {
                skipped_commands += 1;
            }
            ResponseBlockKind::Code => {
                let Some(hint) = block.path_hint.as_deref().and_then(normalize_path_hint) else {
                    skipped_hintless += 1;
                    continue;
                };
                let language = block
                    .language
                    .as_deref()
                    .filter(|token| !token.is_empty())
                    .unwrap_or("text");
                // The fence text is the block text verbatim; the trailing
                // newline keeps the closing fence on its own line.
                patch_text.push_str("```");
                patch_text.push_str(language);
                patch_text.push(' ');
                patch_text.push_str(&hint);
                patch_text.push('\n');
                patch_text.push_str(block.text.trim_end_matches(['\n', '\r']));
                patch_text.push_str("\n```\n\n");
                applied_blocks += 1;
            }
        }
    }
    ResponsePatchPlan {
        patch_text,
        applied_blocks,
        skipped_commands,
        skipped_hintless,
    }
}

/// Renders the actionable blocks' patch text (the plan's string; the
/// convenience wrapper the examples and tests use).
#[must_use]
pub fn blocks_to_patch_text(blocks: &[ResponseBlock]) -> String {
    plan_patch_text(blocks).patch_text
}
