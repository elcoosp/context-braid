//! The `braid pack` subcommand (M145 T3, `docs/milestones/M145.md`): the
//! local CLI over the context-pack builder — build a budgeted, secret-
//! scrubbed context pack for a repository and print it, write it to a
//! file or ingest it into the artifact store as a `context_pack`
//! artifact (M131). Diff text comes from the M83 diff service when
//! `--diff-from-to` is given; the M85 scanner scrubs every file and
//! every provided section (A2: a planted secret never reaches the
//! output). The CI section payload rides the daemon's M75 `BranchCi`
//! adaptation when M146 wires live delivery.

use anyhow::Result;
use braid_git::diff::{DiffRequest, DiffService};
use braid_git::health::{ScanOptions, scan_text};
use braid_store::artifacts::{ArtifactService, DesktopOpener, IngestRequest};
use braid_store::inspection::EntrySecretScanner;
use braid_store::pack::{
    ContextPackBuilder, DefaultPackBuilder, PackFormat, PackLimits, PackRequest, PackSelection,
};
use braid_store::{SqliteStore, default_db_path};
use clap::{Parser, ValueEnum};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The output format (T3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PackFormatArg {
    /// Markdown (the default).
    Markdown,
    /// XML-tagged.
    Xml,
    /// The archive bundle.
    Archive,
}

impl PackFormatArg {
    /// The builder format.
    #[must_use]
    pub fn pack_format(self) -> PackFormat {
        match self {
            Self::Markdown => PackFormat::Markdown,
            Self::Xml => PackFormat::Xml,
            Self::Archive => PackFormat::Archive,
        }
    }
}

/// The `braid pack` argument surface (T3): one repo per invocation.
#[derive(Debug, Parser)]
#[command(name = "braid pack", about = "Build a budgeted context pack (M145)")]
pub struct PackArgs {
    /// The repository root to pack (default: the current directory).
    #[arg(value_name = "REPO", value_hint = clap::ValueHint::AnyPath, default_value = ".")]
    pub repo: PathBuf,
    /// The output format (default markdown).
    #[arg(long, value_enum, value_name = "FORMAT", default_value = "markdown")]
    pub format: PackFormatArg,
    /// The total token budget (default 30000, the M145 A1 shape).
    #[arg(long, value_name = "TOKENS", default_value_t = 30_000)]
    pub tokens: u32,
    /// Include this file first (repeatable; overrides ignore rules).
    #[arg(long = "file", value_name = "PATH")]
    pub files: Vec<String>,
    /// Include a line range of this file (PATH=START-END, 1-based,
    /// inclusive).
    #[arg(long = "range", value_name = "PATH=START-END")]
    pub ranges: Vec<String>,
    /// Render the repo map section (default: on).
    #[arg(long = "no-repo-map")]
    pub no_repo_map: bool,
    /// Include the tree diff between these revisions (the M83 diff
    /// service renders it, e.g. `HEAD~1..HEAD`).
    #[arg(long, value_name = "FROM..TO")]
    pub diff_from_to: Option<String>,
    /// Extra ignore glob (repeatable; `.gitignore`/`.braidignore` apply).
    #[arg(long = "ignore", value_name = "GLOB")]
    pub ignores: Vec<String>,
    /// Write the pack to this file instead of stdout.
    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::AnyPath)]
    pub out: Option<PathBuf>,
    /// Ingest the pack into the artifact store (M131, `context_pack`).
    #[arg(long)]
    pub ingest: bool,
    /// Print the manifest JSON instead of the pack bytes.
    #[arg(long)]
    pub manifest: bool,
    /// The repository display name (default: the directory name).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}

/// The M85 scanner adapter (A2): the same shape the daemon wires for the
/// M134 archive inspector; findings carry rule ids only (INV-08/INV-11).
struct M85Scanner;

impl EntrySecretScanner for M85Scanner {
    fn scan_entry(&self, entry_name: &str, text: &str) -> Vec<braid_store::inspection::SecretHint> {
        let options = ScanOptions::default();
        let report = scan_text(text, entry_name, &options);
        report
            .findings
            .iter()
            .map(|finding| braid_store::inspection::SecretHint {
                rule_id: finding.rule_id.clone(),
                entry: entry_name.to_string(),
            })
            .collect()
    }
}

/// Runs the `braid pack` invocation against the default store when
/// `--ingest` is given.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any storage failure.
pub fn run_pack_command(args: &[String]) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("pack".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = PackArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    let service = if args.ingest {
        let (db, _notice) = SqliteStore::open(&default_db_path())?;
        Some(ArtifactService::new(
            &ArtifactService::default_root(),
            Arc::new(Mutex::new(Box::new(db))),
            None,
            Arc::new(DesktopOpener),
        )?)
    } else {
        None
    };
    run_pack(&args, service.as_ref())
}

/// The injectable handler (tests run it against a fixture repo).
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any build failure.
pub fn run_pack(args: &PackArgs, service: Option<&ArtifactService>) -> Result<()> {
    let mut request = PackRequest::new(&args.repo, args.repo_name());
    request.format = args.format.pack_format();
    request.budget.total_tokens = args.tokens;
    request.include_repo_map = !args.no_repo_map;
    request.extra_ignores.clone_from(&args.ignores);
    for file in &args.files {
        request.selections.push(PackSelection::file(file.clone()));
    }
    for range in &args.ranges {
        request.selections.push(parse_range(range)?);
    }
    if let Some(from_to) = &args.diff_from_to {
        let (from, to) = from_to
            .split_once("..")
            .ok_or_else(|| anyhow::anyhow!("--diff-from-to expects FROM..TO"))?;
        let diff =
            DiffService::global().diff_trees(&args.repo, from, to, DiffRequest::patched())?;
        let text = diff
            .files
            .iter()
            .filter(|file| !file.unified.is_empty())
            .map(|file| file.unified.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            request.include_diff = Some(text);
        }
    }
    let builder =
        DefaultPackBuilder::new(PackLimits::default()).with_secret_scanner(Arc::new(M85Scanner));
    let output = builder.build(&request)?;
    if args.manifest {
        println!("{}", String::from_utf8_lossy(&output.manifest.to_json()?));
        return Ok(());
    }
    if let Some(service) = service {
        let extension = match request.format {
            PackFormat::Markdown => "md",
            PackFormat::Xml => "xml",
            PackFormat::Archive => "zip",
        };
        let short = &output.manifest.sha256[..12];
        let ingested = service.ingest(&IngestRequest {
            name: format!("{}-pack-{short}.{extension}", request.repo_name),
            kind: braid_model::artifact::ArtifactKind::ContextPack,
            bytes: output.bytes.clone(),
            session: None,
            platform: "cli".to_string(),
            url: None,
            repo: Some(request.repo_name.clone()),
            worktree: None,
            origin: braid_model::artifact::ArtifactOrigin::CliIngest,
        })?;
        println!(
            "ingested artifact {} (sha256 {})",
            ingested.id, ingested.sha256
        );
    }
    if let Some(out) = &args.out {
        std::fs::write(out, &output.bytes)?;
        println!("wrote {} bytes to {}", output.bytes.len(), out.display());
    } else if !args.ingest {
        use std::io::Write as _;
        std::io::stdout().write_all(&output.bytes)?;
    }
    println!(
        "# pack: {} tokens of {} budget; sha256 {}; {} included, {} excluded, {} budget-skipped{}",
        output.manifest.estimated_tokens,
        output.manifest.budget_tokens,
        output.manifest.sha256,
        output.manifest.included.len(),
        output.manifest.excluded.len(),
        output.manifest.budget_skipped,
        if output.manifest.truncated {
            "; truncated"
        } else {
            ""
        }
    );
    Ok(())
}

impl PackArgs {
    /// The repository display name.
    fn repo_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| {
            self.repo.file_name().map_or_else(
                || "repo".to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        })
    }
}

/// Parses `PATH=START-END` into a line-range selection.
fn parse_range(range: &str) -> Result<PackSelection> {
    let (path, span) = range
        .rsplit_once('=')
        .ok_or_else(|| anyhow::anyhow!("--range expects PATH=START-END"))?;
    let (start, end) = span
        .split_once('-')
        .ok_or_else(|| anyhow::anyhow!("--range expects PATH=START-END"))?;
    let start: u32 = start.parse()?;
    let end: u32 = end.parse()?;
    Ok(PackSelection::lines(path.to_string(), start, end))
}
