//! The M150 agent hand-off pack builder (`docs/milestones/M150.md`): a
//! structured, bounded hand-off — goal, decisions, current diff, open
//! questions and relevant files — built from user-provided notes and local
//! state, so a task can continue in another agent without pasting a raw
//! transcript.
//!
//! > **T1.** Build a hand-off pack: goal, decisions, current diff, open
//! > questions, relevant files — from user-provided notes and local state,
//! > optionally summarized by on-device models (M188); user reviews before
//! > sending.
//! > **A1.** Hand-off includes no raw prior conversation unless the user
//! > pastes it; content is previewed.
//! > **T3.** Link source and target sessions for provenance.
//! > **A2.** Linked sessions are visible in both timelines.
//!
//! Everything is **bounded and deterministic** (INV-13: bounded resources;
//! INV-11: untrusted content is data): every section is capped, output
//! bytes depend only on the request (no timestamps — the manifest hash is
//! reproducible, the T3 provenance anchor), and the pack never pulls a raw
//! conversation on its own — the only way prior conversation text reaches
//! the output is an explicit `pasted_conversation` field the user set (A1,
//! fail closed). The manifest lists every included section with a short
//! preview so the user can review the pack before sending (A1: "content is
//! previewed"). The acceptance criteria are pinned by
//! `crates/braid-store/tests/handoff.rs`; the build hot path rides
//! `benches/handoff_criterion.rs` (INV-16).

use crate::cas::hash_hex;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

/// The maximum bytes of the goal section (INV-13).
const MAX_GOAL_BYTES: usize = 2 * 1024;
/// The maximum bytes of each decision / open-question line (INV-13).
const MAX_LINE_BYTES: usize = 512;
/// The maximum number of decisions / open questions / relevant files kept
/// before the rest ride the aggregate drop counters (INV-13).
const MAX_LIST_ROWS: usize = 64;
/// The maximum bytes of the current-diff section (INV-13).
const MAX_DIFF_BYTES: usize = 32 * 1024;
/// The maximum bytes of pasted conversation the builder keeps (A1: the
/// only channel raw conversation can enter through; INV-13 bounds it).
const MAX_PASTED_BYTES: usize = 24 * 1024;
/// The bytes of each section preview the manifest carries (A1: preview).
const PREVIEW_BYTES: usize = 160;
/// The heuristic chars-per-token estimate the manifest reports (matches the
/// M145 pack builder's generic family ratio).
const CHARS_PER_TOKEN: u64 = 3;

/// One rendered section of the hand-off pack (A1: "content is previewed").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffSection {
    /// Which section this is.
    pub kind: HandoffSectionKind,
    /// The rendered byte count (the preview is a slice; this is the truth).
    pub bytes: usize,
    /// The first `PREVIEW_BYTES` bytes of the section, for review.
    pub preview: String,
}

/// The section vocabulary (T1: goal, decisions, current diff, open
/// questions, relevant files; plus the A1 pasted-conversation channel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HandoffSectionKind {
    /// The task goal (T1).
    Goal,
    /// The decisions made so far (T1).
    Decisions,
    /// The current diff (T1).
    CurrentDiff,
    /// The open questions (T1).
    OpenQuestions,
    /// The relevant file paths (T1).
    RelevantFiles,
    /// Conversation the user explicitly pasted (A1: the only raw-conversation
    /// channel).
    PastedConversation,
}

impl HandoffSectionKind {
    /// The stable section heading.
    #[must_use]
    pub fn heading(self) -> &'static str {
        match self {
            Self::Goal => "Goal",
            Self::Decisions => "Decisions",
            Self::CurrentDiff => "Current diff",
            Self::OpenQuestions => "Open questions",
            Self::RelevantFiles => "Relevant files",
            Self::PastedConversation => "Pasted conversation (user-supplied)",
        }
    }
}

/// The deterministic manifest (T3 provenance anchor + A1 preview).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffManifest {
    /// The reproducible SHA-256 of the rendered pack bytes (T3 provenance).
    pub sha256: String,
    /// The source session id, when the CLI links one (T3).
    pub source_session: Option<String>,
    /// The target session id, when the CLI links one (T3).
    pub target_session: Option<String>,
    /// One row per rendered section, with a preview (A1: content previewed).
    pub sections: Vec<HandoffSection>,
    /// The approximate token estimate of the pack (INV-16 reporting).
    pub estimated_tokens: u64,
    /// Whether the pack carries raw prior conversation (A1: `false` unless
    /// the user pasted it).
    pub included_raw_conversation: bool,
    /// The number of decisions dropped for the section cap (INV-13).
    pub decisions_dropped: usize,
    /// The number of open questions dropped for the section cap (INV-13).
    pub questions_dropped: usize,
    /// The number of relevant files dropped for the section cap (INV-13).
    pub files_dropped: usize,
}

impl HandoffManifest {
    /// Serializes the manifest to deterministic JSON (T3: the provenance
    /// document the store stamps).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] if serialization fails (it cannot for this shape,
    /// but the contract is honest about the fallible boundary).
    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }
}

/// The built hand-off pack (T1).
#[derive(Debug, Clone)]
pub struct HandoffPack {
    /// The rendered Markdown bytes.
    pub bytes: Vec<u8>,
    /// The deterministic manifest (T3 provenance + A1 preview).
    pub manifest: HandoffManifest,
}

/// The user-provided input (T1: "from user-provided notes and local state").
///
/// The builder never reads prior conversation itself (A1); the only raw
/// conversation that can reach the output is [`HandoffRequest::pasted_conversation`].
#[derive(Debug, Clone)]
pub struct HandoffRequest {
    /// The task goal (T1).
    pub goal: String,
    /// The decisions made so far (T1).
    pub decisions: Vec<String>,
    /// The open questions (T1).
    pub open_questions: Vec<String>,
    /// Relevant file paths (T1: paths only — content is never inlined, so a
    /// planted file cannot reach the recipient as executable text, INV-11).
    pub relevant_files: Vec<String>,
    /// The current diff text (T1).
    pub current_diff: Option<String>,
    /// Raw conversation the user explicitly pasted (A1: `None` keeps the pack
    /// conversation-free).
    pub pasted_conversation: Option<String>,
    /// The source session id (T3 linking).
    pub source_session: Option<String>,
    /// The target session id (T3 linking).
    pub target_session: Option<String>,
}

impl HandoffRequest {
    /// A minimal request with just a goal (the common "continue this task"
    /// shape).
    #[must_use]
    pub fn new(goal: &str) -> Self {
        Self {
            goal: goal.to_string(),
            decisions: Vec::new(),
            open_questions: Vec::new(),
            relevant_files: Vec::new(),
            current_diff: None,
            pasted_conversation: None,
            source_session: None,
            target_session: None,
        }
    }
}

/// The per-section caps (INV-13: bounded resources). Defaults match the
/// constants above; a caller tightens them for a smaller model budget.
#[derive(Debug, Clone, Copy)]
pub struct HandoffLimits {
    /// The goal section byte cap.
    pub goal_bytes: usize,
    /// The per-line byte cap (decisions, questions, files).
    pub line_bytes: usize,
    /// The per-list row cap (decisions, questions, files).
    pub list_rows: usize,
    /// The current-diff section byte cap.
    pub diff_bytes: usize,
    /// The pasted-conversation byte cap (A1 channel, INV-13 bounded).
    pub pasted_bytes: usize,
}

impl Default for HandoffLimits {
    fn default() -> Self {
        Self {
            goal_bytes: MAX_GOAL_BYTES,
            line_bytes: MAX_LINE_BYTES,
            list_rows: MAX_LIST_ROWS,
            diff_bytes: MAX_DIFF_BYTES,
            pasted_bytes: MAX_PASTED_BYTES,
        }
    }
}

/// The hand-off pack builder seam (T1): one implementation today, the place
/// a future on-device summarizer (M188) drops in without touching callers.
pub trait HandoffPackBuilder: Send + Sync {
    /// Builds the hand-off pack for `request` (T1).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] for rendering failures.
    fn build(&self, request: &HandoffRequest) -> Result<HandoffPack>;
}

/// The default builder: pure, deterministic, bounded (INV-11/INV-13).
pub struct DefaultHandoffBuilder {
    limits: HandoffLimits,
}

impl DefaultHandoffBuilder {
    /// Creates a builder with the given per-section caps.
    #[must_use]
    pub fn new(limits: HandoffLimits) -> Self {
        Self { limits }
    }

    /// A bounded preview of `bytes` for the manifest (A1: content previewed).
    fn preview(bytes: &[u8]) -> String {
        let end = bytes.len().min(PREVIEW_BYTES);
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    }

    /// Renders one list section, returning the rendered bytes and how many
    /// rows were dropped for the cap (INV-13).
    fn render_list(&self, heading: &str, rows: &[String], out: &mut String) -> (usize, usize) {
        let kept = rows.iter().take(self.limits.list_rows);
        let mut rendered_bytes = 0;
        // writeln! to a String cannot fail (M29 rationale)
        let _ = writeln!(out, "## {heading}");
        for row in kept {
            let trimmed = truncate_bytes(row, self.limits.line_bytes);
            // writeln! to a String cannot fail (M29 rationale)
            let _ = writeln!(out, "- {trimmed}");
            rendered_bytes += trimmed.len() + 3;
        }
        let dropped = rows.len().saturating_sub(self.limits.list_rows);
        (rendered_bytes, dropped)
    }
}

impl Default for DefaultHandoffBuilder {
    fn default() -> Self {
        Self::new(HandoffLimits::default())
    }
}

impl HandoffPackBuilder for DefaultHandoffBuilder {
    fn build(&self, request: &HandoffRequest) -> Result<HandoffPack> {
        let mut body = String::new();
        let mut sections: Vec<HandoffSection> = Vec::new();

        let goal = truncate_bytes(&request.goal, self.limits.goal_bytes);
        let mut section = String::new();
        // writeln! to a String cannot fail (M29 rationale)
        let _ = writeln!(section, "## Goal");
        // writeln! to a String cannot fail (M29 rationale)
        let _ = writeln!(section, "{goal}");
        let goal_bytes = section.len();
        sections.push(HandoffSection {
            kind: HandoffSectionKind::Goal,
            bytes: goal_bytes,
            preview: Self::preview(section.as_bytes()),
        });
        body.push_str(&section);

        let (dec_bytes, dec_dropped) = self.render_list("Decisions", &request.decisions, &mut body);
        if dec_bytes > 0 {
            sections.push(HandoffSection {
                kind: HandoffSectionKind::Decisions,
                bytes: dec_bytes,
                preview: Self::preview(&body.as_bytes()[body.len() - dec_bytes..]),
            });
        }

        let (diff_bytes, _) = match &request.current_diff {
            Some(diff) => {
                let trimmed = truncate_bytes(diff, self.limits.diff_bytes);
                let mut block = String::new();
                // writeln! to a String cannot fail (M29 rationale)
                let _ = writeln!(block, "## Current diff");
                // writeln! to a String cannot fail (M29 rationale)
                let _ = writeln!(block, "```diff");
                // writeln! to a String cannot fail (M29 rationale)
                let _ = writeln!(block, "{trimmed}");
                // writeln! to a String cannot fail (M29 rationale)
                let _ = writeln!(block, "```");
                let block_bytes = block.len();
                sections.push(HandoffSection {
                    kind: HandoffSectionKind::CurrentDiff,
                    bytes: block_bytes,
                    preview: Self::preview(block.as_bytes()),
                });
                body.push_str(&block);
                (block_bytes, 0)
            }
            None => (0, 0),
        };
        // bound for the section contract; the diff size is reported via the section bytes (M29 rationale)
        let _ = diff_bytes;

        let (q_bytes, q_dropped) =
            self.render_list("Open questions", &request.open_questions, &mut body);
        if q_bytes > 0 {
            sections.push(HandoffSection {
                kind: HandoffSectionKind::OpenQuestions,
                bytes: q_bytes,
                preview: Self::preview(&body.as_bytes()[body.len() - q_bytes..]),
            });
        }

        let (f_bytes, f_dropped) =
            self.render_list("Relevant files", &request.relevant_files, &mut body);
        if f_bytes > 0 {
            sections.push(HandoffSection {
                kind: HandoffSectionKind::RelevantFiles,
                bytes: f_bytes,
                preview: Self::preview(&body.as_bytes()[body.len() - f_bytes..]),
            });
        }

        let included_raw_conversation = request.pasted_conversation.is_some();
        if let Some(pasted) = &request.pasted_conversation {
            let trimmed = truncate_bytes(pasted, self.limits.pasted_bytes);
            let mut block = String::new();
            // writeln! to a String cannot fail (M29 rationale)
            let _ = writeln!(block, "## Pasted conversation (user-supplied)");
            // writeln! to a String cannot fail (M29 rationale)
            let _ = writeln!(block, "```text");
            // writeln! to a String cannot fail (M29 rationale)
            let _ = writeln!(block, "{trimmed}");
            // writeln! to a String cannot fail (M29 rationale)
            let _ = writeln!(block, "```");
            let block_bytes = block.len();
            sections.push(HandoffSection {
                kind: HandoffSectionKind::PastedConversation,
                bytes: block_bytes,
                preview: Self::preview(block.as_bytes()),
            });
            body.push_str(&block);
        }

        let bytes = body.into_bytes();
        let estimated_tokens = (bytes.len() as u64) / CHARS_PER_TOKEN;
        let manifest = HandoffManifest {
            sha256: hash_hex(&bytes),
            source_session: request.source_session.clone(),
            target_session: request.target_session.clone(),
            sections,
            estimated_tokens,
            included_raw_conversation,
            decisions_dropped: dec_dropped,
            questions_dropped: q_dropped,
            files_dropped: f_dropped,
        };
        Ok(HandoffPack { bytes, manifest })
    }
}

/// Truncates `text` to at most `max_bytes` on a UTF-8 boundary (INV-13:
/// bounded output; never splits a codepoint).
fn truncate_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_string();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    //! The `build()` invariants are pinned here; the ROADMAP acceptance
    //! criteria (A1 raw conversation, A2 linking) are pinned in the
    //! integration suite under `tests/`.

    use super::*;

    #[test]
    fn truncate_respects_char_boundary() {
        let truncated = truncate_bytes("héllo world", 4);
        assert!(truncated.ends_with('…'));
        assert_eq!(truncate_bytes("abc", 10), "abc");
    }

    #[test]
    fn empty_request_still_links_sessions() {
        let builder = DefaultHandoffBuilder::default();
        let mut request = HandoffRequest::new("ship the patch");
        request.source_session = Some("s1".to_string());
        request.target_session = Some("s2".to_string());
        let pack = builder.build(&request).expect("build");
        assert_eq!(pack.manifest.source_session.as_deref(), Some("s1"));
        assert_eq!(pack.manifest.target_session.as_deref(), Some("s2"));
        assert!(!pack.manifest.included_raw_conversation);
    }
}
