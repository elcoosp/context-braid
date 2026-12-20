//! The `braid standup` subcommand (M194 T2/T3, `docs/milestones/M194.md`):
//! the local CLI over the standup and changelog generator — folds the
//! durable store rows (M195 provenance, M144 artifact ledger, M72
//! sessions) into the engine and prints the summary in one of the three
//! T2 formats. Fully offline (A2): the only input is the local store.
//!
//! The report frame is localized through the CLI catalogs (INV-07); the
//! items are data-driven metadata (titles, subjects, agent ids), so the
//! summaries carry no session content beyond titles/notes (A1).

use anyhow::{Context, Result};
use braid_daemon::standup::collect_standup_input;
use braid_model::standup::{StandupWindow, build_report};
use braid_model::standup_render::{StandupCopy, StandupFormat, render};
use braid_store::{SqliteStore, default_db_path};
use clap::{Parser, ValueEnum};
use std::path::PathBuf;

/// The `--window` values (T1: "daily/weekly summary").
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WindowArg {
    /// The UTC day containing now.
    Day,
    /// The Monday-based UTC week containing now.
    Week,
}

impl From<WindowArg> for StandupWindow {
    fn from(value: WindowArg) -> Self {
        match value {
            WindowArg::Day => Self::Day,
            WindowArg::Week => Self::Week,
        }
    }
}

/// The `--format` values (T2: Markdown/clipboard, Slack-style,
/// release-notes draft).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FormatArg {
    /// GitHub-flavored Markdown (the clipboard path).
    Markdown,
    /// The Slack-style digest.
    Slack,
    /// The release-notes draft (shipped work only).
    ReleaseNotes,
}

impl From<FormatArg> for StandupFormat {
    fn from(value: FormatArg) -> Self {
        match value {
            FormatArg::Markdown => Self::Markdown,
            FormatArg::Slack => Self::Slack,
            FormatArg::ReleaseNotes => Self::ReleaseNotes,
        }
    }
}

/// The `braid standup` argument surface (T2/T3).
#[derive(Debug, Parser)]
#[command(
    name = "braid standup",
    about = "Generate the standup summary and changelog draft (M194)"
)]
pub struct StandupArgs {
    /// The window to summarize (T1).
    #[arg(long, value_enum, default_value_t = WindowArg::Day)]
    pub window: WindowArg,
    /// The output format (T2).
    #[arg(long, value_enum, default_value_t = FormatArg::Markdown)]
    pub format: FormatArg,
    /// Emit the machine-readable report JSON instead of rendered text.
    #[arg(long)]
    pub json: bool,
    /// Write the output to this file instead of stdout (the clipboard
    /// path).
    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::AnyPath)]
    pub out: Option<PathBuf>,
}

/// Runs the `braid standup` invocation against the default store.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems or storage failures.
pub fn run_standup_command(args: &[String]) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("standup".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = StandupArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    let (store, _notice) = SqliteStore::open(&default_db_path())?;
    run_standup(&args, &store)
}

/// The injectable handler (tests run it against the in-memory store).
///
/// # Errors
///
/// [`anyhow::Error`] for fold or render failures.
pub fn run_standup(args: &StandupArgs, store: &dyn braid_store::store::BraidStore) -> Result<()> {
    let now_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|err| anyhow::anyhow!("system clock before the epoch: {err}"))?
            .as_millis(),
    )
    .map_err(|err| anyhow::anyhow!("system clock out of range: {err}"))?;
    let input = collect_standup_input(store, now_ms, args.window.into())
        .context("collecting the standup window's rows")?;
    let report = build_report(&input);
    if args.json {
        let json = serde_json::to_string_pretty(&report).context("serializing the report")?;
        println!("{json}");
        return Ok(());
    }
    let text = render(&report, args.format.into(), &localized_copy());
    if let Some(path) = &args.out {
        std::fs::write(path, &text).with_context(|| format!("writing {}", path.display()))?;
        println!("wrote standup to {}", path.display());
        return Ok(());
    }
    print!("{text}");
    Ok(())
}

/// The localized frame copy (INV-07): the `CONTEXT_BRAID_LOCALE`
/// override wins, else English — the same resolution the help strings
/// use.
#[must_use]
pub fn localized_copy() -> StandupCopy {
    let locale = std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    StandupCopy {
        title: rust_i18n::t!("standup.title", locale = locale.as_str()).to_string(),
        sessions: rust_i18n::t!("standup.sessions", locale = locale.as_str()).to_string(),
        work: rust_i18n::t!("standup.work", locale = locale.as_str()).to_string(),
        commits: rust_i18n::t!("standup.commits", locale = locale.as_str()).to_string(),
        pulls: rust_i18n::t!("standup.pulls", locale = locale.as_str()).to_string(),
        other: rust_i18n::t!("standup.other", locale = locale.as_str()).to_string(),
        empty: rust_i18n::t!("standup.empty", locale = locale.as_str()).to_string(),
        release_notes: rust_i18n::t!("standup.release_notes", locale = locale.as_str()).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::standup::WorkKind;
    use braid_store::InMemoryStore;
    use braid_store::store::{BraidStore, StoredLedgerEntry};

    #[test]
    fn args_parse_with_defaults() {
        let args = StandupArgs::try_parse_from(["standup"]).expect("defaults parse");
        assert_eq!(args.window, WindowArg::Day);
        assert_eq!(args.format, FormatArg::Markdown);
        assert!(!args.json);
        let args = StandupArgs::try_parse_from([
            "standup",
            "--window",
            "week",
            "--format",
            "release-notes",
            "--json",
        ])
        .expect("explicit values parse");
        assert_eq!(args.window, WindowArg::Week);
        assert_eq!(args.format, FormatArg::ReleaseNotes);
        assert!(args.json);
    }

    #[test]
    fn copy_resolves_in_every_supported_locale() {
        // INV-07: all 14 shipped locales resolve every frame key (the
        // rust-i18n fallback renders the key itself when one is missing).
        for locale in [
            "en", "fr", "zh-CN", "zh-TW", "pt-BR", "ja", "de", "es", "it", "nl", "pl", "ru", "tr",
            "ko",
        ] {
            for key in [
                "standup.title",
                "standup.sessions",
                "standup.work",
                "standup.commits",
                "standup.pulls",
                "standup.other",
                "standup.empty",
                "standup.release_notes",
            ] {
                let rendered = rust_i18n::t!(key, locale = locale).to_string();
                assert_ne!(rendered, key, "locale {locale} is missing {key}");
                assert!(!rendered.is_empty());
            }
        }
        let copy = localized_copy();
        assert!(!copy.title.is_empty());
        assert!(!copy.empty.is_empty());
        assert!(!copy.release_notes.is_empty());
    }

    #[test]
    fn runs_against_the_in_memory_store() {
        let store = InMemoryStore::new();
        // test fixture: the seed write is verified through the read path below, not here (M29 T2)
        // test fixture: the seed write is verified through the read path, not here (M29 T2)
        let _ = store.record_ledger_entry(&StoredLedgerEntry {
            artifact_id: "art-1".to_string(),
            operation: "apply".to_string(),
            detail: "hand-edited the flake config".to_string(),
            base_sha: String::new(),
            result_sha: String::new(),
            worktree: "/repos/web".to_string(),
            at_ms: u64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("clock after the epoch")
                    .as_millis(),
            )
            .unwrap_or(0),
        });
        let args = StandupArgs::try_parse_from(["standup"]).expect("defaults parse");
        // The injectable handler prints; capture via the report path by
        // asserting it does not error and the render covers the row.
        let result = run_standup(&args, &store);
        assert!(result.is_ok());
        let now_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after the epoch")
                .as_millis(),
        )
        .unwrap_or(0);
        let input =
            collect_standup_input(&store, now_ms, StandupWindow::Day).expect("fold succeeds");
        assert_eq!(input.work.len(), 1);
        assert_eq!(input.work[0].kind, WorkKind::Commit);
        assert_eq!(input.work[0].subject, "hand-edited the flake config");
    }
}
