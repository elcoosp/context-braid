//! M77 (`docs/milestones/M77.md`): the receipts hot paths — the last-good
//! cache read the dashboard assembly performs per repository per build (T1)
//! and the "since last visit" highlight mapping (T3). A bench never panics
//! (workspace lints deny `expect`/`panic!`).

use braid_git::ForgePrCreate;
use braid_git::forge_worker::{cached_pr_receipts, receipts_fresh, receipts_stale};
use braid_model::MergedPr;
use criterion::{Criterion, criterion_group, criterion_main};

fn receipt(number: u64) -> MergedPr {
    MergedPr {
        number,
        title: format!("feat: merged #{number}"),
        url: format!("https://github.com/o/r/{number}"),
        merged_at_ms: 1_796_635_800_000,
        author: "octo".to_string(),
        base_branch: "main".to_string(),
        is_new: false,
    }
}

fn bench_cache_reads(c: &mut Criterion) {
    // Prime the process-global H-031 cache through a real refresh against a
    // synthetic repository (the forge_github.rs fixture convention).
    struct QuietForge;
    #[async_trait::async_trait]
    impl braid_git::forge::Forge for QuietForge {
        fn capabilities(&self) -> braid_git::forge_capabilities::ForgeCapabilities {
            braid_git::forge_capabilities::ForgeCapabilities::all()
        }

        async fn repo_info(
            &self,
            _repo: &braid_git::forge::ForgeRepoRef,
        ) -> Result<braid_git::forge::ForgeRepoInfo, braid_git::forge::ForgeError> {
            Ok(braid_git::forge::ForgeRepoInfo {
                default_branch: "main".into(),
                html_url: "https://github.com/o/r".into(),
            })
        }
        async fn branch_checks(
            &self,
            _repo: &braid_git::forge::ForgeRepoRef,
            _branch: &str,
        ) -> Result<braid_git::forge::ChecksSummary, braid_git::forge::ForgeError> {
            Ok(braid_git::forge::ChecksSummary {
                state: "success".into(),
            })
        }
        async fn pull_requests(
            &self,
            _repo: &braid_git::forge::ForgeRepoRef,
            _branch: &str,
        ) -> Result<Vec<MergedPr>, braid_git::forge::ForgeError> {
            Ok((0..10).map(receipt).collect())
        }
        async fn workflow_runs(
            &self,
            _repo: &braid_git::forge::ForgeRepoRef,
            _branch: &str,
        ) -> Result<Vec<braid_git::forge::ForgeWorkflowRun>, braid_git::forge::ForgeError> {
            Ok(Vec::new())
        }
        async fn issues(
            &self,
            _repo: &braid_git::forge::ForgeRepoRef,
        ) -> Result<Vec<braid_git::forge::ForgeIssue>, braid_git::forge::ForgeError> {
            Ok(Vec::new())
        }
    }

    /// The fixture forge does not implement PR create — the default body
    /// answers `Unsupported` (M79 T3 capability honesty).
    impl ForgePrCreate for QuietForge {}

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|_err| std::process::exit(1));
    let dir = tempfile::tempdir().unwrap_or_else(|_err| std::process::exit(1));
    let repo = dir.path().join("r");
    std::fs::create_dir_all(&repo).unwrap_or_else(|_err| std::process::exit(1));
    std::fs::write(repo.join("seed.txt"), "seed\n").unwrap_or_else(|_err| std::process::exit(1));
    let setup: [&[&str]; 6] = [
        &["init", "-b", "main"],
        &["config", "user.email", "bench@contextbraid.dev"],
        &["config", "user.name", "bench"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    ];
    for args in setup {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .ok();
    }
    runtime.block_on(async {
        let refresher =
            braid_git::forge_worker::ForgeRefresher::new(std::sync::Arc::new(QuietForge));
        let _ = refresher.refresh(&repo).await;
    });

    let key = repo.to_string_lossy().into_owned();
    c.bench_function("m77_cached_receipts_read", |b| {
        b.iter(|| {
            cached_pr_receipts(&key).map_or(0, |(sha, prs, ci)| sha.len() + prs.len() + ci.len())
        });
    });
    c.bench_function("m77_receipts_freshness_checks", |b| {
        b.iter(|| (receipts_fresh(&key), receipts_stale(&key)));
    });
    c.bench_function("m77_since_last_visit_marking", |b| {
        b.iter(|| {
            let prs: Vec<MergedPr> = (0..10)
                .map(receipt)
                .map(|mut pr| {
                    pr.is_new = pr.merged_at_ms > 1_796_000_000_000;
                    pr
                })
                .collect();
            prs.iter().filter(|pr| pr.is_new).count()
        });
    });
}

criterion_group!(benches, bench_cache_reads);
criterion_main!(benches);
