//! The `braid prompts` subcommand (M149 T2/T3, `docs/milestones/M149.md`):
//! the local CLI over the prompt library — initialize the starter library
//! (T3), list and search the scanned documents, render one with the five
//! plan variables (A1: resolved or clearly flagged), and import/export
//! the library through plain folders (T2: git-friendly). Every read
//! mirrors the scan into the store index (T1: "indexed in the store").
//!
//! The library is Markdown + frontmatter files in a user-visible folder
//! (T1; default `<run dir>/prompts`, `--library` for a git-friendly
//! folder of the user's choice). The "send to tab" half of T2 rides the
//! M146 composer-delivery seam in the extension and the hotkeys ride the
//! native app (M96/M98) — the M145/M150 convention: the CLI renders and
//! prints, the UI surfaces ride their owning milestones.

use anyhow::{Context, Result};
use braid_store::prompt_library::{
    LibraryScan, PromptVars, default_prompts_dir, export_folder, import_folder, init_folder,
    render, scan_library, search,
};
use braid_store::store::{BraidStore, StoredPromptIndex};
use braid_store::{SqliteStore, default_db_path};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// The `braid prompts` argument surface (T2/T3).
#[derive(Debug, Parser)]
#[command(name = "braid prompts", about = "The reusable prompt library (M149)")]
pub struct PromptsArgs {
    /// The subcommand.
    #[command(subcommand)]
    pub command: PromptsCommand,
    /// The library folder (default: `<run dir>/prompts`).
    #[arg(long, value_name = "DIR", global = true, value_hint = clap::ValueHint::DirPath)]
    pub library: Option<PathBuf>,
}

/// The `braid prompts` subcommands (T2/T3).
#[derive(Debug, Subcommand)]
pub enum PromptsCommand {
    /// Write the starter library (code review, bug fix, test generation,
    /// migration) into the folder; existing files are never overwritten.
    Init,
    /// List the library (name, scope, tags, description); mirrors the
    /// scan into the store index (T1).
    List {
        /// Restrict the listing to one scope.
        #[arg(long, value_enum, value_name = "SCOPE")]
        scope: Option<ScopeArg>,
    },
    /// Search the library by name, tags, description and body (T2).
    Search {
        /// The query (a name hit outranks a tag hit, then description,
        /// then body).
        #[arg(value_name = "QUERY")]
        query: String,
    },
    /// Render one prompt with the five plan variables (A1: every
    /// placeholder resolves or stays flagged).
    Render {
        /// The prompt name (frontmatter `name`).
        #[arg(value_name = "NAME")]
        name: String,
        /// The `{{repo}}` value.
        #[arg(long, value_name = "REPO")]
        repo: Option<String>,
        /// The `{{branch}}` value.
        #[arg(long, value_name = "BRANCH")]
        branch: Option<String>,
        /// The `{{diff}}` value ("-" reads the diff from stdin).
        #[arg(long, value_name = "DIFF")]
        diff: Option<String>,
        /// The `{{failing_tests}}` value.
        #[arg(long, value_name = "TESTS")]
        failing_tests: Option<String>,
        /// The `{{selection}}` value.
        #[arg(long, value_name = "TEXT")]
        selection: Option<String>,
    },
    /// Import the valid `.md` documents of a folder into the library
    /// (idempotent: existing names are skipped, never overwritten).
    Import {
        /// The folder to import from.
        #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
        from: PathBuf,
    },
    /// Export the library's valid documents into a plain folder (T2).
    Export {
        /// The folder to export into.
        #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
        to: PathBuf,
    },
}

/// The scope filter for `braid prompts list`.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum ScopeArg {
    /// Available everywhere.
    Global,
    /// One project group (M71).
    Project,
    /// One repository.
    Repo,
}

impl ScopeArg {
    /// The scope vocabulary (`global` / `project` / `repo`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
            Self::Repo => "repo",
        }
    }
}

/// The entry (`braid prompts …`).
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any library/store failure.
pub fn run_prompts_command(args: &[String]) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("prompts".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = PromptsArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    run_prompts(&args)
}

/// The injectable handler.
///
/// # Errors
///
/// [`anyhow::Error`] for any library/store failure.
pub fn run_prompts(args: &PromptsArgs) -> Result<()> {
    let library = args.library.clone().unwrap_or_else(default_prompts_dir);
    match &args.command {
        PromptsCommand::Init => {
            let written = init_folder(&library)?;
            println!(
                "initialized {} starter file(s) in {}",
                written,
                library.display()
            );
            Ok(())
        }
        PromptsCommand::List { scope } => {
            let scan = scan_library(&library)?;
            sync_index(&scan)?;
            for document in &scan.documents {
                if scope.is_some_and(|want| want.as_str() != document.frontmatter.scope.as_str()) {
                    continue;
                }
                let tags = if document.frontmatter.tags.is_empty() {
                    String::from("-")
                } else {
                    document.frontmatter.tags.join(",")
                };
                println!(
                    "{}\t{}\t{}\t{}",
                    document.frontmatter.name,
                    document.frontmatter.scope.as_str(),
                    tags,
                    document.frontmatter.description,
                );
            }
            for invalid in &scan.invalid {
                println!("# invalid: {} — {}", invalid.path.display(), invalid.reason);
            }
            Ok(())
        }
        PromptsCommand::Search { query } => {
            let scan = scan_library(&library)?;
            sync_index(&scan)?;
            let hits = search(&scan.documents, query);
            if hits.is_empty() {
                println!("no prompt matches `{query}`");
                return Ok(());
            }
            for document in hits {
                println!(
                    "{}\t{}",
                    document.frontmatter.name, document.frontmatter.description
                );
            }
            Ok(())
        }
        PromptsCommand::Render {
            name,
            repo,
            branch,
            diff,
            failing_tests,
            selection,
        } => {
            let scan = scan_library(&library)?;
            let document = scan
                .documents
                .iter()
                .find(|document| document.frontmatter.name.eq_ignore_ascii_case(name))
                .with_context(|| format!("no prompt named `{name}` in {}", library.display()))?;
            let vars = PromptVars {
                repo: repo.clone(),
                branch: branch.clone(),
                diff: read_diff(diff.as_ref())?,
                failing_tests: failing_tests.clone(),
                selection: selection.clone(),
            };
            let out = render(document, &vars);
            if out.missing.is_empty() {
                println!("# resolved: complete");
            } else {
                // A1: clearly flagged, INV-15 honest state.
                println!("# unresolved: {}", out.missing.join(", "));
            }
            print!("{}", out.text);
            Ok(())
        }
        PromptsCommand::Import { from } => {
            let report = import_folder(from, &library)?;
            println!(
                "imported {} file(s), skipped {} existing, {} invalid",
                report.imported, report.skipped_existing, report.invalid
            );
            Ok(())
        }
        PromptsCommand::Export { to } => {
            let exported = export_folder(&library, to)?;
            println!("exported {} file(s) to {}", exported, to.display());
            Ok(())
        }
    }
}

/// Mirrors the scan into the store index (T1: "indexed in the store").
/// The store is best-effort: a missing/unopenable database keeps the CLI
/// working (the folder stays the source of truth) — the failure prints a
/// note instead of failing the command.
///
/// # Errors
///
/// [`anyhow::Error`] when the store opens but the sync itself fails.
fn sync_index(scan: &LibraryScan) -> Result<()> {
    let db = match SqliteStore::open(&default_db_path()) {
        Ok((db, _notice)) => db,
        Err(error) => {
            println!("# store index skipped: {error}");
            return Ok(());
        }
    };
    let rows: Vec<StoredPromptIndex> = scan
        .documents
        .iter()
        .map(|document| StoredPromptIndex::of(document, now_ms()))
        .collect();
    let live = db.sync_prompt_index(&rows)?;
    println!("# store index: {live} prompt(s)");
    Ok(())
}

/// The sync stamp (epoch ms; 0 when the clock is unreadable — the index
/// stays correct, only the stamp loses ordering).
#[must_use]
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Reads the diff value ("-" switches to stdin so a pipeline can feed
/// the pack without shell-quoting it).
///
/// # Errors
///
/// [`anyhow::Error`] when stdin cannot be read.
fn read_diff(diff: Option<&String>) -> Result<Option<String>> {
    if diff.is_some_and(|value| value == "-") {
        let mut buffer = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut buffer)
            .context("reading the diff from stdin")?;
        Ok(Some(buffer))
    } else {
        Ok(diff.cloned())
    }
}
