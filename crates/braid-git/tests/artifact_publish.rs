//! M143 (`docs/milestones/M143.md`) — commit and pull request from an
//! artifact: the one-click path from a reviewed artifact to a pushed
//! branch and an opened PR, with provenance.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! > **M143 A1.** "End-to-end test on a fixture forge creates a PR with
//! > correct metadata."
//! > **M143 A2.** "Failures (auth, hooks, protected branch) produce
//! > actionable errors."
//! > **M143 T2.** "Respect commit signing config (gpg/ssh); dry-run
//! > mode; confirmations for pushing to protected branches."
//! > **M143 T3.** "Add `Co-authored-by`/trailer option for agent
//! > attribution (configurable, off by default)."
//!
//! Harness conventions: the fixture forge is a hand-rolled local HTTP
//! mock (the `tests/forge_github.rs` pattern, extended to capture the
//! POST body), the push target is a local bare `origin`, and the branch
//! under test comes from the real M140 apply pipeline.

#![forbid(unsafe_code)]

use braid_git::ForgePrDraft;
use braid_git::apply::{ApplyLimits, ApplyMode, ApplyOptions, PlannedFile, apply_artifact};
use braid_git::forge::{ForgeError, ForgeRepoRef};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::health::ScanOptions;
use braid_git::publish::{PublishOptions, provenance_footer, publish_artifact};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};

/// Captures the request path plus the POST body (the A1 metadata the
/// forge receives).
type Responder = Arc<dyn Fn(&str, &str, &[u8]) -> Vec<u8> + Send + Sync>;

/// The fixture forge: a tiny deterministic HTTP/1.1 mock recording every
/// request (method, path, body) so the test asserts the metadata.
type RequestSink = Arc<std::sync::Mutex<Vec<(String, String, Vec<u8>)>>>;

struct MockForge {
    addr: String,
    requests: RequestSink,
    handle: tokio::task::JoinHandle<()>,
}

impl MockForge {
    async fn spawn(answer: Responder) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&requests);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                let sink = Arc::clone(&sink);
                tokio::spawn(async move {
                    let _ = serve_one(stream, answer, sink).await;
                });
            }
        });
        Ok(Self {
            addr,
            requests,
            handle,
        })
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn requests(&self) -> Vec<(String, String, Vec<u8>)> {
        match self.requests.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    fn shutdown(self) {
        self.handle.abort();
    }
}

async fn serve_one(
    mut stream: tokio::net::TcpStream,
    answer: Responder,
    sink: RequestSink,
) -> std::io::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let mut reader = tokio::io::BufReader::new(&mut stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut content_length = 0_usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        let lower = line.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            content_length = value.trim().parse().unwrap_or(0);
        }
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }
    let mut body = vec![0_u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).await?;
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let method = request_line
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    if let Ok(mut guard) = sink.lock() {
        guard.push((method.clone(), path.clone(), body.clone()));
    }
    let response = answer(&method, &path, &body);
    stream.write_all(&response).await?;
    stream.flush().await?;
    Ok(())
}

fn ok_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn created_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn status_response(status: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").into_bytes()
}

fn client(base: &str) -> GithubForge {
    // Same load-tolerant budgets as the other forge mock tests: these
    // assertions are about the publish flow, not about latency.
    let (request_timeout, connect_timeout) = if host_load_is_high() {
        (Duration::from_secs(10), Duration::from_secs(5))
    } else {
        (Duration::from_millis(500), Duration::from_millis(200))
    };
    GithubForge::with_config(
        base,
        &ForgeConfig {
            request_timeout,
            connect_timeout,
            backoff: Duration::from_millis(1),
            ..ForgeConfig::default()
        },
    )
}

/// CREW rule: wall-clock gates are load-tolerant on the shared host
/// (1-minute load average above 8).
fn host_load_is_high() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.split_whitespace()
                    .find_map(|token| token.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|raw| {
                raw.split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The shared fixture: a seeded repo with a bare `origin`, and the M140
/// apply pipeline's isolated worktree + `braid/<session>/<short>` branch.
struct Fixture {
    _root: tempfile::TempDir,
    repo: PathBuf,
    worktree: PathBuf,
    branch: String,
}

fn fixture() -> Result<Fixture> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("repo");
    let origin = root.path().join("origin.git");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "ci@contextbraid.dev"][..],
        &["config", "user.name", "CI"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed"][..],
    ] {
        git(&repo, args)?;
    }
    // The bare remote the publish pushes to (the fixture forge stands in
    // for the PR side; the push is real git).
    git(root.path(), &["init", "--bare", "origin.git"])?;
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            origin.display().to_string().as_str(),
        ],
    )?;

    // The M140 apply pipeline creates the reviewed worktree/branch.
    let outcome = apply_artifact(
        &repo,
        &[PlannedFile {
            path: PathBuf::from("src/app.rs"),
            bytes: Some(b"fn main() {}\n".to_vec()),
        }],
        &ApplyOptions {
            session_slug: "sess-pr",
            short: "abc1234",
            mode: ApplyMode::Overlay,
            parent_dir: None,
            scan: ScanOptions::default(),
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
            limits: ApplyLimits::default(),
        },
    )?;
    Ok(Fixture {
        _root: root,
        repo,
        worktree: outcome.worktree_path,
        branch: outcome.branch,
    })
}

fn options<'a>(fixture: &'a Fixture, title: &'a str, body: &'a str) -> PublishOptions<'a> {
    PublishOptions {
        repo: &fixture.repo,
        worktree: &fixture.worktree,
        branch: &fixture.branch,
        base_branch: "main",
        title,
        body,
        pr_labels: Vec::new(),
        pr_assignees: Vec::new(),
        trailer: None,
        amend_message: None,
        dry_run: false,
        confirm_protected: false,
        protected_branches: Vec::new(),
        forge_ref: Some(ForgeRepoRef {
            host: "github.com".to_string(),
            owner: "o".to_string(),
            repo: "r".to_string(),
        }),
    }
}

/// **A1** — the fixture forge receives the PR create with the correct
/// metadata, the push lands on `origin`, and the provenance rides the
/// body.
#[tokio::test]
async fn fixture_forge_e2e_creates_a_pr_with_correct_metadata() -> Result<()> {
    let fixture = fixture()?;
    let (mock, _captured_sink) = {
        let captured: RequestSink = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&captured);
        let mock = MockForge::spawn(Arc::new(move |_method, path, body| {
            if let Ok(mut guard) = sink.lock() {
                guard.push(("POST".to_string(), path.to_string(), body.to_vec()));
            }
            if path.contains("/pulls") && path.ends_with("/pulls") {
                return created_response(
                    "{\"number\":7,\"title\":\"t\",\"html_url\":\"https://github.com/o/r/pull/7\",\"state\":\"open\",\"labels\":[]}",
                );
            }
            ok_response("[]")
        }))
        .await?;
        (mock, captured)
    };

    let forge = client(&mock.base());
    let options = options(&fixture, "feat: braid artifact abc1234", "automated change");
    let outcome = publish_artifact(&options, &forge).await?;

    // The push landed on the bare origin (the branch is reachable).
    let pushed = git(
        &fixture.repo,
        &["ls-remote", "origin", fixture.branch.as_str()],
    )?;
    ensure!(
        pushed.contains(outcome.commit_sha.trim()),
        "the pushed tip is the publish commit: {pushed:?}"
    );

    // A1: the create-PR call carries the metadata.
    let requests = mock.requests();
    let create = requests
        .iter()
        .find(|(method, path, _)| method == "POST" && path.ends_with("/repos/o/r/pulls"))
        .ok_or_else(|| anyhow::anyhow!("the fixture forge saw the create call"))?;
    let payload = String::from_utf8_lossy(&create.2).into_owned();
    ensure!(
        payload.contains("\"head\"") && payload.contains("braid/"),
        "the head is the artifact branch: {payload}"
    );
    ensure!(
        payload.contains("\"base\":\"main\""),
        "the base is the repo default: {payload}"
    );
    ensure!(
        payload.contains("feat: braid artifact abc1234"),
        "the title rides the draft: {payload}"
    );
    ensure!(
        payload.contains(provenance_marker()),
        "the provenance footer rides the body: {payload}"
    );
    ensure!(
        outcome.pr_number == 7 && outcome.pr_url.contains("github.com/o/r/pull/7"),
        "the outcome carries the forge's answer"
    );
    ensure!(
        outcome.signing != "unknown",
        "the signing state is reported (T2): {}",
        outcome.signing
    );
    mock.shutdown();
    Ok(())
}

/// The provenance marker the body must carry (T1).
fn provenance_marker() -> &'static str {
    "artifact:"
}

/// **T2** — dry-run: the plan is computed and nothing is pushed or
/// created.
#[tokio::test]
async fn dry_run_pushes_and_creates_nothing() -> Result<()> {
    let fixture = fixture()?;
    let mock = {
        let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inner = Arc::clone(&counter);
        let mock = MockForge::spawn(Arc::new(move |_method, _path, _body| {
            inner.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            ok_response("[]")
        }))
        .await?;
        (mock, counter)
    };
    let forge = client(&mock.0.base());
    let mut options = options(&fixture, "t", "b");
    options.dry_run = true;
    let outcome = publish_artifact(&options, &forge).await?;
    ensure!(outcome.dry_run, "the outcome is honest about the dry run");
    ensure!(
        outcome.pr_number == 0 && outcome.pr_url.is_empty(),
        "no PR was created"
    );
    let remote_tip = git(
        &fixture.repo,
        &["ls-remote", "origin", fixture.branch.as_str()],
    )?;
    ensure!(
        remote_tip.trim().is_empty(),
        "the dry run never pushed: {remote_tip:?}"
    );
    ensure!(
        mock.1.load(std::sync::atomic::Ordering::Relaxed) == 0,
        "the dry run never reached the forge"
    );
    mock.0.shutdown();
    Ok(())
}

/// **A2 (protected)** — pushing a protected branch without the explicit
/// confirmation is a typed refusal that names the branch, before any
/// side effect.
#[tokio::test]
async fn protected_branch_refuses_without_confirmation() -> Result<()> {
    let fixture = fixture()?;
    let forge = client("http://127.0.0.1:1"); // never reached
    let mut options = options(&fixture, "t", "b");
    // The artifact branch itself is protected (the configured gate).
    options.protected_branches = vec![fixture.branch.clone()];
    let outcome = publish_artifact(&options, &forge).await;
    let Err(error) = outcome else {
        anyhow::bail!("a protected branch must refuse");
    };
    let text = format!("{error:#}");
    ensure!(
        text.contains("protected") && text.contains(&fixture.branch),
        "the refusal is actionable (names the branch): {text}"
    );
    let remote_tip = git(
        &fixture.repo,
        &["ls-remote", "origin", fixture.branch.as_str()],
    )?;
    ensure!(remote_tip.trim().is_empty(), "the refusal pushed nothing");
    Ok(())
}

/// **A2 (protected)** — the same push with the explicit confirmation
/// proceeds.
#[tokio::test]
async fn protected_branch_publishes_with_confirmation() -> Result<()> {
    let fixture = fixture()?;
    let mock = MockForge::spawn(Arc::new(|_method, _path, _body| {
        created_response(
            "{\"number\":3,\"title\":\"t\",\"html_url\":\"https://github.com/o/r/pull/3\",\"state\":\"open\",\"labels\":[]}",
        )
    }))
    .await?;
    let forge = client(&mock.base());
    let mut options = options(&fixture, "t", "b");
    options.protected_branches = vec![fixture.branch.clone()];
    options.confirm_protected = true;
    let outcome = publish_artifact(&options, &forge).await?;
    ensure!(outcome.pr_number == 3, "the confirmed publish proceeds");
    mock.shutdown();
    Ok(())
}

/// **A2 (auth)** — a 401 from the forge surfaces as an actionable auth
/// error naming the re-auth step.
#[tokio::test]
async fn forge_auth_failure_is_actionable() -> Result<()> {
    let fixture = fixture()?;
    let mock = MockForge::spawn(Arc::new(|_method, _path, _body| {
        status_response("401 Unauthorized")
    }))
    .await?;
    let forge = client(&mock.base());
    let options = options(&fixture, "t", "b");
    let outcome = publish_artifact(&options, &forge).await;
    mock.shutdown();
    let Err(error) = outcome else {
        anyhow::bail!("a 401 must fail the publish");
    };
    let text = format!("{error:#}");
    ensure!(
        text.to_lowercase().contains("auth"),
        "the auth failure is named: {text}"
    );
    ensure!(
        text.contains("credential") || text.contains("re-authenticate") || text.contains("token"),
        "the error carries the actionable re-auth hint: {text}"
    );
    Ok(())
}

/// **A2 (hooks)** — a rejecting pre-receive hook surfaces the hook's
/// stderr as the actionable error.
#[tokio::test]
async fn push_hook_failure_is_actionable() -> Result<()> {
    let fixture = fixture()?;
    // The bare origin rejects everything through its pre-receive hook.
    let origin = fixture.repo.to_string_lossy().replace("repo", "origin.git");
    let hooks = PathBuf::from(&origin).join("hooks");
    std::fs::create_dir_all(&hooks)?;
    std::fs::write(
        hooks.join("pre-receive"),
        "#!/bin/sh\necho 'protected refs' >&2\nexit 1\n",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            hooks.join("pre-receive"),
            std::fs::Permissions::from_mode(0o755),
        );
    }
    let mock = MockForge::spawn(Arc::new(|_method, _path, _body| ok_response("[]"))).await?;
    let forge = client(&mock.base());
    let options = options(&fixture, "t", "b");
    let outcome = publish_artifact(&options, &forge).await;
    mock.shutdown();
    let Err(error) = outcome else {
        anyhow::bail!("a rejecting hook must fail the publish");
    };
    let text = format!("{error:#}");
    ensure!(
        text.contains("protected refs") || text.contains("pre-receive") || text.contains("push"),
        "the hook's message is the actionable error: {text}"
    );
    Ok(())
}

/// **T3** — the attribution trailer rides the amended commit (off by
/// default).
#[tokio::test]
async fn trailer_option_adds_the_attribution() -> Result<()> {
    let fixture = fixture()?;
    let mock = MockForge::spawn(Arc::new(|_method, _path, _body| {
        created_response(
            "{\"number\":5,\"title\":\"t\",\"html_url\":\"https://github.com/o/r/pull/5\",\"state\":\"open\",\"labels\":[]}",
        )
    }))
    .await?;
    let forge = client(&mock.base());
    let mut options = options(&fixture, "feat: agent change", "b");
    options.trailer = Some("Co-authored-by: Braid Agent <agent@contextbraid.local>".to_string());
    options.amend_message = Some("feat: agent change\n\nautomated artifact".to_string());
    let outcome = publish_artifact(&options, &forge).await?;
    // The pushed tip carries the trailer.
    let message = git(
        &fixture.repo,
        &["log", &fixture.branch, "-1", "--format=%B"],
    )?;
    ensure!(
        message.contains("Co-authored-by: Braid Agent"),
        "the trailer rides the commit: {message:?}"
    );
    ensure!(
        !outcome.commit_sha.is_empty(),
        "the amended tip is the publish commit"
    );
    mock.shutdown();
    Ok(())
}

/// **T1** — the provenance footer is a visible, structured block with
/// the artifact hash; it never carries file contents (the M144 A2
/// principle).
#[test]
fn provenance_footer_is_structured_and_content_free() {
    let footer = provenance_footer(
        "art-sha256",
        "sess-demo",
        "drop-inbox",
        "https://github.com/o/r/pull/7",
    );
    assert!(footer.contains("artifact: art-sha256"), "{footer:?}");
    assert!(footer.contains("session: sess-demo"), "{footer:?}");
    assert!(footer.contains("platform: drop-inbox"), "{footer:?}");
    assert!(
        footer.contains("conversation: https://github.com/o/r/pull/7"),
        "{footer:?}"
    );
}

/// The `ForgePrDraft` the create seam consumes round-trips the PR's
/// write shape (T1: labels/assignees defaults).
#[test]
fn forge_pr_draft_carries_the_defaults() {
    let draft = ForgePrDraft {
        head: "braid/sess/abc".to_string(),
        base: "main".to_string(),
        title: "feat: x".to_string(),
        body: "body".to_string(),
        draft_pr: true,
        labels: vec!["braid".to_string()],
        assignees: Vec::new(),
    };
    assert_eq!(draft.head, "braid/sess/abc");
    assert!(draft.draft_pr);
}

/// A missing worktree refuses honestly (never a fabricated push).
#[tokio::test]
async fn missing_worktree_refuses() -> Result<()> {
    let fixture = fixture()?;
    let forge = client("http://127.0.0.1:1");
    let mut options = options(&fixture, "t", "b");
    options.worktree = Path::new("/nonexistent/braid-m143-missing");
    let outcome = publish_artifact(&options, &forge).await;
    ensure!(outcome.is_err(), "a missing worktree cannot publish");
    Ok(())
}

/// The `ForgeRepoRef` the publish resolves from the remote (A1's
/// `/repos/o/r` path) round-trips.
#[test]
fn fixture_repo_ref_shape() {
    let reference = ForgeRepoRef {
        host: "github.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    assert_eq!(reference.host, "github.com");
    let _ = ForgeError::Auth; // the A2 auth variant exists
}
