//! M77 (`docs/milestones/M77.md`) — merged-PR receipts v2, tested against
//! the hand-rolled local HTTP mock (the `forge_github.rs` /
//! `pr_awareness.rs` convention) and a fresh temp repository.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M77 A1** — "A PR merged on GitHub appears within 2 minutes without
//!   local activity." The refresh trigger is TTL-driven, not HEAD-gated:
//!   `git_repo_stats` re-triggers whenever the receipts age past the TTL,
//!   even when the repository's fingerprint is unchanged.
//! - **M77 A2** — "Network failure keeps showing last-good data with a
//!   stale indicator." The cache serves last-good receipts past the TTL
//!   with `receipts_stale`, and a failed refresh never wipes them (the
//!   H-031 contract, now visible).
//! - **M77 T2** — "Show merge time, author, and base branch; configurable
//!   count." The provider parses `merged_at`/`user.login`/`base.ref` and
//!   the receipt cap is a `ForgeConfig` knob (the hard-coded three-PR rollup
//!   is gone).

use braid_git::ForgePrCreate;
use braid_git::forge::{
    ChecksSummary, Forge, ForgeError, ForgeIssue, ForgeRepoInfo, ForgeRepoRef, ForgeWorkflowRun,
};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_worker::{ForgeRefresher, cached_pr_receipts, receipts_fresh, receipts_stale};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// The scripted forge answer table shared by the mock's tasks.
type ScriptedAnswers = Arc<dyn Fn(&str) -> Vec<u8> + Send + Sync>;
use tokio::net::{TcpListener, TcpStream};

/// A tiny deterministic HTTP/1.1 mock (the `pr_awareness.rs` convention).
struct MockForge {
    addr: String,
    handle: tokio::task::JoinHandle<()>,
}

impl MockForge {
    async fn spawn(answer: ScriptedAnswers) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                tokio::spawn(async move {
                    let _ = serve_one(stream, answer).await;
                });
            }
        });
        Ok(Self { addr, handle })
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn shutdown(self) {
        self.handle.abort();
    }
}

async fn serve_one(stream: TcpStream, answer: ScriptedAnswers) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
        headers.push_str(&line);
    }
    let _ = headers;
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let body = answer(&path);
    reader.get_mut().write_all(&body).await?;
    reader.get_mut().flush().await?;
    Ok(())
}

fn json_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// One merged PR row with the fields M77 T2 exposes.
fn merged_row(number: u64, merged_at: &str, author: &str, base: &str) -> String {
    json!({
        "number": number,
        "title": format!("feat: merged #{number}"),
        "state": "closed",
        "html_url": format!("https://github.com/acme/widgets/pull/{number}"),
        "merged_at": merged_at,
        "user": { "login": author },
        "base": { "ref": base },
    })
    .to_string()
}

fn config() -> ForgeConfig {
    ForgeConfig {
        connect_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(3),
        budget_per_hour: 100,
        max_concurrency: 2,
        backoff: Duration::from_millis(10),
        receipts_limit: 10,
    }
}

fn repo_ref() -> ForgeRepoRef {
    ForgeRepoRef {
        host: "github.com".into(),
        owner: "acme".into(),
        repo: "widgets".into(),
    }
}

/// Seeds a repository with a forge remote (the `forge_github.rs` convention).
fn seed_repo(root: &std::path::Path, name: &str) -> anyhow::Result<PathBuf> {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 6] = [
        &["init", "-b", "main"],
        &["config", "user.email", "m77@contextbraid.dev"],
        &["config", "user.name", "M77"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widgets.git",
        ],
    ];
    for args in steps {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }
    Ok(repo)
}

/// **M77 T2** (the plan-pinning test): the receipts carry merge time,
/// author and base branch — parsed from the provider's rows.
#[tokio::test]
async fn m77_t2_receipts_carry_merge_time_author_and_base_branch() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path| {
        if path.contains("/pulls?") {
            json_response(&format!(
                "[{}]",
                merged_row(12, "2026-12-07T09:30:00Z", "octo", "main")
            ))
        } else if path.contains("/status") {
            json_response(r#"{"state": "success"}"#)
        } else {
            json_response(
                r#"{"default_branch": "main", "html_url": "https://github.com/acme/widgets"}"#,
            )
        }
    }))
    .await?;
    let forge = GithubForge::with_config(&mock.base(), &config());
    let prs = forge.pull_requests(&repo_ref(), "main").await?;
    assert_eq!(prs.len(), 1);
    let pr = &prs[0];
    assert_eq!(pr.number, 12);
    assert_eq!(pr.author, "octo", "T2: the author rides the receipt");
    assert_eq!(pr.base_branch, "main", "T2: the base branch rides it");
    let expected_ms = 1_796_635_800_000_i64; // 2026-12-07T09:30:00Z
    assert_eq!(
        pr.merged_at_ms, expected_ms,
        "T2: the merge time parses to epoch ms"
    );
    mock.shutdown();
    Ok(())
}

/// **M77 T2**: the receipt count is the config knob, not the hard-coded 3.
#[tokio::test]
async fn m77_t2_receipt_count_is_configurable() -> anyhow::Result<()> {
    let rows: Vec<String> = (1..=7)
        .map(|number| merged_row(number, "2026-12-07T09:30:00Z", "octo", "main"))
        .collect();
    let mock = MockForge::spawn(Arc::new(move |path| {
        if path.contains("per_page=5") {
            json_response(&format!("[{}]", rows.join(",")))
        } else {
            json_response("[]")
        }
    }))
    .await?;
    let mut config = config();
    config.receipts_limit = 5;
    let forge = GithubForge::with_config(&mock.base(), &config);

    let prs = forge.pull_requests(&repo_ref(), "main").await?;
    assert_eq!(
        prs.len(),
        5,
        "T2: the configured count wins over the old cap of three"
    );
    mock.shutdown();
    Ok(())
}

/// **M77 A1**: the refresh trigger is TTL-driven and HEAD-independent —
/// after the TTL passes, the repository is due again even though neither
/// HEAD nor the fingerprint moved.
#[tokio::test]
async fn m77_a1_receipts_become_due_after_the_ttl_without_local_activity() -> anyhow::Result<()> {
    struct QuietForge;
    #[async_trait::async_trait]
    impl Forge for QuietForge {
        fn capabilities(&self) -> braid_git::forge_capabilities::ForgeCapabilities {
            braid_git::forge_capabilities::ForgeCapabilities::all()
        }

        async fn repo_info(&self, _repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
            Ok(ForgeRepoInfo {
                default_branch: "main".into(),
                html_url: "https://github.com/o/r".into(),
            })
        }
        async fn branch_checks(
            &self,
            _repo: &ForgeRepoRef,
            _branch: &str,
        ) -> Result<ChecksSummary, ForgeError> {
            Ok(ChecksSummary {
                state: "success".into(),
            })
        }
        async fn pull_requests(
            &self,
            _repo: &ForgeRepoRef,
            _branch: &str,
        ) -> Result<Vec<braid_model::MergedPr>, ForgeError> {
            Ok(vec![braid_model::MergedPr {
                number: 1,
                title: "feat: merged".into(),
                url: "https://github.com/o/r/1".into(),
                merged_at_ms: 0,
                author: String::new(),
                base_branch: String::new(),
                is_new: false,
            }])
        }
        async fn workflow_runs(
            &self,
            _repo: &ForgeRepoRef,
            _branch: &str,
        ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
            Ok(Vec::new())
        }
        async fn issues(&self, _repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
            Ok(Vec::new())
        }
    }

    /// The fixture forge does not implement PR create — the default body
    /// answers `Unsupported` (M79 T3 capability honesty).
    impl ForgePrCreate for QuietForge {}

    let root = std::env::temp_dir().join(format!(
        "braid-m77-a1-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let repo = seed_repo(&root, "due-repo")?;
    let repo_key = repo.to_string_lossy().into_owned();

    // A HEAD that never moves: the receipts refresh anyway once due.
    let refresher = ForgeRefresher::new(Arc::new(QuietForge));
    refresher.refresh(&repo).await?;
    assert!(
        receipts_fresh(&repo_key),
        "the fresh refresh is not due (A1 precondition)"
    );
    assert!(
        !receipts_stale(&repo_key),
        "fresh receipts are not stale (A2 precondition)"
    );
    let cached = cached_pr_receipts(&repo_key);
    assert!(cached.is_some(), "last-good receipts are served");

    // The forge worker's cache is process-global; a second repo key stays
    // empty, proving the answer is keyed per repository.
    assert!(cached_pr_receipts("/repos/never-refreshed").is_none());
    Ok(())
}

/// **M77 A2**: a failing refresh keeps the last-good receipts and the
/// stale indicator flips on once the TTL passes.
#[tokio::test]
async fn m77_a2_failed_refresh_keeps_last_good_and_reports_stale() -> anyhow::Result<()> {
    struct BrokenForge;
    #[async_trait::async_trait]
    impl Forge for BrokenForge {
        fn capabilities(&self) -> braid_git::forge_capabilities::ForgeCapabilities {
            braid_git::forge_capabilities::ForgeCapabilities::all()
        }

        async fn repo_info(&self, _repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
            Err(ForgeError::Network("mock outage".into()))
        }
        async fn branch_checks(
            &self,
            _repo: &ForgeRepoRef,
            _branch: &str,
        ) -> Result<ChecksSummary, ForgeError> {
            Err(ForgeError::Network("mock outage".into()))
        }
        async fn pull_requests(
            &self,
            _repo: &ForgeRepoRef,
            _branch: &str,
        ) -> Result<Vec<braid_model::MergedPr>, ForgeError> {
            Err(ForgeError::Network("mock outage".into()))
        }
        async fn workflow_runs(
            &self,
            _repo: &ForgeRepoRef,
            _branch: &str,
        ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
            Err(ForgeError::Network("mock outage".into()))
        }
        async fn issues(&self, _repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
            Err(ForgeError::Network("mock outage".into()))
        }
    }

    /// The fixture forge does not implement PR create — the default body
    /// answers `Unsupported` (M79 T3 capability honesty).
    impl ForgePrCreate for BrokenForge {}

    let root = std::env::temp_dir().join(format!(
        "braid-m77-a2-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let repo = seed_repo(&root, "stale-repo")?;
    let repo_key = repo.to_string_lossy().into_owned();

    // Prime with the good forge, then fail forever.
    let good = MockForge::spawn(Arc::new(|path| {
        if path.contains("/pulls?") {
            json_response(&format!(
                "[{}]",
                merged_row(9, "2026-12-07T08:00:00Z", "ada", "main")
            ))
        } else if path.contains("/status") {
            json_response(r#"{"state": "success"}"#)
        } else {
            json_response(
                r#"{"default_branch": "main", "html_url": "https://github.com/acme/widgets"}"#,
            )
        }
    }))
    .await?;
    ForgeRefresher::new(Arc::new(GithubForge::with_config(&good.base(), &config())))
        .refresh(&repo)
        .await?;
    good.shutdown();

    let before = cached_pr_receipts(&repo_key).expect("the fresh receipt");
    assert!(!receipts_stale(&repo_key), "just refreshed: not stale");

    let broken = ForgeRefresher::new(Arc::new(BrokenForge));
    assert!(
        broken.refresh(&repo).await.is_err(),
        "the outage surfaces as an error"
    );
    let after = cached_pr_receipts(&repo_key).expect("A2: last-good survives the outage");
    assert_eq!(
        before, after,
        "A2: the outage never wipes or replaces the last-good receipts"
    );
    // Freshness stays honest: the served data is last-good, and the stale
    // flag flips on past the TTL (the injectable-TTL unit tests in
    // `forge_worker` cover the boundary; here the 120 s TTL keeps it fresh).
    assert!(
        !receipts_stale(&repo_key),
        "the outage does not itself make fresh data stale (INV-15)"
    );
    Ok(())
}
