//! The editor-agent title heuristics (M58 T3, `docs/milestones/M58.md`):
//! the Accessibility-title fallback when no companion extension reports an
//! editor-embedded agent. Pure and conservative — a window title yields a
//! status only when it carries a known agent-panel marker *and* an
//! activity glyph, so a plain file title is never misread as agent state
//! (INV-15: honest state). The marker tables are the documented vocabulary
//! the editor registry (M59) extends as editors evolve.

use braid_model::domain::AgentStatus;
use braid_platform::EditorWindowDetails;
use std::path::Path;

/// Agent-panel title markers (lowercase, substring match): editors append
/// these when their agent panel owns the window.
pub const AGENT_PANEL_MARKERS: [&str; 8] = [
    "copilot chat",
    "cursor agent",
    "agent panel",
    "zed agent",
    "cline",
    "continue",
    "codeium",
    "aider",
];

/// Activity glyphs editors put in window titles while their agent is
/// producing output.
pub const WORKING_GLYPHS: [char; 3] = ['●', '⏺', '◐'];

/// Attention glyphs: a permission prompt or a paused agent waiting on the
/// user.
pub const ATTENTION_GLYPHS: [char; 2] = ['⚠', '⏸'];

/// Maps one editor window title onto the cockpit status grammar. `None`
/// when the title carries no agent-panel marker (a plain file title is
/// not agent state) or no glyph (the panel is open but the agent is
/// neither working nor asking — honestly `Idle`-shaped absence).
#[must_use]
pub fn agent_status_from_title(title: &str) -> Option<AgentStatus> {
    let lower = title.to_lowercase();
    if !AGENT_PANEL_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return None;
    }
    if title.chars().any(|glyph| ATTENTION_GLYPHS.contains(&glyph)) {
        return Some(AgentStatus::NeedsAttention);
    }
    if title.chars().any(|glyph| WORKING_GLYPHS.contains(&glyph)) {
        return Some(AgentStatus::Working);
    }
    None
}

/// The fallback answer for one repository: whether a favorite-editor
/// window shows it, and the strongest agent status its titles hint at
/// (`Idle` when windows are present but no title carries an agent signal —
/// the pre-M58 shape). Attention outranks working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorFallback {
    /// A favorite-editor window shows this repository.
    pub present: bool,
    /// The title-heuristic status for the synthetic editor tab.
    pub status: AgentStatus,
}

/// Derives the fallback for `repo_path` from the editor window details
/// (M58 T3): the same window matching `list_editor_windows` used (exact
/// path or path prefix), now with the title heuristics applied.
#[must_use]
pub fn editor_fallback(details: &[EditorWindowDetails], repo_path: &Path) -> EditorFallback {
    let mut present = false;
    let mut status = AgentStatus::Idle;
    for detail in details {
        if detail.repo_path != repo_path && !detail.repo_path.starts_with(repo_path) {
            continue;
        }
        present = true;
        match (agent_status_from_title(&detail.title), &status) {
            (Some(AgentStatus::NeedsAttention), _) => status = AgentStatus::NeedsAttention,
            (Some(AgentStatus::Working), AgentStatus::Idle) => status = AgentStatus::Working,
            _ => {}
        }
    }
    EditorFallback { present, status }
}

#[cfg(test)]
mod tests {
    use super::{AGENT_PANEL_MARKERS, EditorFallback, agent_status_from_title, editor_fallback};
    use braid_model::domain::AgentStatus;
    use braid_platform::EditorWindowDetails;
    use std::path::{Path, PathBuf};

    /// Marker/glyph tables stay non-empty and lowercase — the documented
    /// vocabulary the registry extends.
    #[test]
    fn m58_marker_tables_are_lowercase_and_populated() {
        assert!(AGENT_PANEL_MARKERS.len() >= 8);
        for marker in AGENT_PANEL_MARKERS {
            assert_eq!(marker, marker.to_lowercase(), "{marker} is lowercase");
        }
    }

    /// A plain file title is never agent state (INV-15).
    #[test]
    fn m58_plain_titles_stay_idle() {
        for title in [
            "main.rs — braid — Cursor",
            "README.md — context-braid",
            "● main.rs — braid", // the dirty-file dot is not an agent glyph
        ] {
            assert_eq!(
                agent_status_from_title(title),
                None,
                "'{title}' carries no agent panel marker"
            );
        }
    }

    /// An agent-panel title with an activity glyph reads as working; with
    /// an attention glyph as needs-attention (which outranks working).
    #[test]
    fn m58_agent_titles_map_onto_the_cockpit_grammar() {
        assert_eq!(
            agent_status_from_title("● main.rs — Copilot Chat — repo"),
            Some(AgentStatus::Working)
        );
        assert_eq!(
            agent_status_from_title("⏺ Cursor Agent — repo"),
            Some(AgentStatus::Working)
        );
        assert_eq!(
            agent_status_from_title("⚠ Copilot Chat — permission requested"),
            Some(AgentStatus::NeedsAttention)
        );
        // A panel title without a glyph is honest absence: the panel is
        // open but the agent is neither working nor asking.
        assert_eq!(agent_status_from_title("Copilot Chat — repo"), None);
    }

    /// The fallback aggregates per repository: presence matches the same
    /// window rule the editor listing used, attention outranks working,
    /// and empty titles keep the pre-M58 idle shape.
    #[test]
    fn m58_editor_fallback_aggregates_per_repository() {
        let repo = Path::new("/repos/alpha");
        let details = |title: &str, path: &str| EditorWindowDetails {
            repo_path: PathBuf::from(path),
            title: title.to_string(),
        };

        let no_windows = editor_fallback(&[], repo);
        assert_eq!(
            no_windows,
            EditorFallback {
                present: false,
                status: AgentStatus::Idle,
            }
        );

        let working = editor_fallback(&[details("⏺ Cursor Agent — alpha", "/repos/alpha")], repo);
        assert!(working.present);
        assert_eq!(working.status, AgentStatus::Working);

        let attention = editor_fallback(
            &[
                details("⏺ Cursor Agent — alpha", "/repos/alpha"),
                details("⚠ Copilot Chat — alpha", "/repos/alpha"),
            ],
            repo,
        );
        assert_eq!(
            attention.status,
            AgentStatus::NeedsAttention,
            "attention outranks working"
        );

        let quiet = editor_fallback(&[details("", "/repos/alpha")], repo);
        assert!(quiet.present, "the window is there");
        assert_eq!(quiet.status, AgentStatus::Idle, "no title signal yet");
    }
}
