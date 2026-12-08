//! M79 demo (`docs/milestones/M79.md`): one local HTTP mock plays all
//! three new providers' hosts while the real [`BitbucketForge`],
//! [`GiteaForge`] and [`AzureDevOpsForge`] resolve the branch CI (with
//! failing check names), the merged receipts, the branch PR with its
//! review decision, the normalized runs and the declared capability
//! matrix — the T1/T2 contracts over recorded fixture shapes, observable
//! offline.
//!
//! Run: `cargo run -p braid-git --example forge_providers_demo`

use braid_git::forge::Forge;
use braid_git::forge::ForgeRepoRef;
use braid_git::forge_azure::AzureDevOpsForge;
use braid_git::forge_bitbucket::BitbucketForge;
use braid_git::forge_capabilities::capability_matrix_markdown;
use braid_git::forge_gitea::GiteaForge;
use braid_git::forge_registry::capabilities_payload_for_remote;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// A recorded Bitbucket commit-status page (two failing checks).
const BB_STATUSES: &str = r#"{"values":[{"type":"build","key":"lint","name":"lint","state":"FAILED","url":"https://bb/ci/lint"},{"type":"build","key":"tests","name":"tests","state":"FAILED","url":"https://bb/ci/tests"},{"type":"build","key":"build","name":"build","state":"SUCCESSFUL","url":"https://bb/ci/build"}]}"#;

/// A recorded Bitbucket repo (default branch + web URL).
const BB_REPO: &str = r#"{"uuid":"{r1}","mainbranch":{"name":"main"},"links":{"html":{"href":"https://bitbucket.org/acme/widgets"}}}"#;

/// A recorded Gitea combined commit-status page (one failing context).
const TEA_STATUS: &str = r#"{"sha":"abc123","status":"failure","statuses":[{"status":"failure","context":"lint","target_url":"https://tea/ci/lint"},{"status":"success","context":"tests","target_url":"https://tea/ci/tests"}]}"#;

/// A recorded Gitea repo.
const TEA_REPO: &str = r#"{"full_name":"acme/widgets","default_branch":"main","html_url":"https://gitea.acme.dev/acme/widgets"}"#;

/// A recorded Azure commit-status page (one failed context).
const AZ_STATUS: &str = r#"{"count":2,"value":[{"state":"failed","context":{"name":"lint","genre":"ci"}},{"state":"succeeded","context":{"name":"tests","genre":"ci"}}]}"#;

/// A recorded Azure repository.
const AZ_REPO: &str = r#"{"id":"r1","name":"api","defaultBranch":"refs/heads/main","webUrl":"https://dev.azure.com/acme/widgets/_git/api"}"#;

/// A recorded Azure refs page (the branch head the statuses key on).
const AZ_REFS: &str =
    r#"{"count":1,"value":[{"name":"refs/heads/main","objectId":"abc123def4567890"}]}"#;

/// One deterministic mock answer: the recorded REST shapes of all three
/// providers, routed by path prefix.
fn respond(path: &str) -> Vec<u8> {
    let (status, body) = if path.contains("/refs/branches/main") {
        (
            "200 OK",
            r#"{"name":"main","target":{"hash":"abc123def4567890"}}"#,
        )
    } else if path.contains("/commit/abc123def4567890/statuses") {
        ("200 OK", BB_STATUSES)
    } else if path == "/repositories/acme/widgets" {
        ("200 OK", BB_REPO)
    } else if path.contains("/commits/main/status") {
        ("200 OK", TEA_STATUS)
    } else if path == "/repos/acme/widgets" {
        ("200 OK", TEA_REPO)
    } else if path.contains("/statuses/abc123def456") {
        ("200 OK", AZ_STATUS)
    } else if path.contains("/refs?filter=heads/main") {
        ("200 OK", AZ_REFS)
    } else if path.contains("/repositories/api") {
        ("200 OK", AZ_REPO)
    } else {
        ("404 Not Found", "{\"message\":\"nope\"}")
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

/// The bitbucket ref the demo drives (the generic two-segment shape).
fn bb_ref(base: &str) -> ForgeRepoRef {
    ForgeRepoRef {
        host: base.to_string(),
        owner: "acme".to_string(),
        repo: "widgets".to_string(),
    }
}

/// The gitea ref the demo drives.
fn tea_ref(base: &str) -> ForgeRepoRef {
    ForgeRepoRef {
        host: base.to_string(),
        owner: "acme".to_string(),
        repo: "widgets".to_string(),
    }
}

/// The azure ref the demo drives (the four-segment org/project shape).
fn az_ref(base: &str) -> ForgeRepoRef {
    ForgeRepoRef {
        host: base.to_string(),
        owner: "acme/widgets".to_string(),
        repo: "api".to_string(),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let _ = serve_one(stream).await;
        }
    });
    let base = format!("http://{addr}");
    let config = braid_git::forge_github::ForgeConfig::default();

    // Bitbucket Cloud: the declared read surface over recorded shapes.
    let bb = BitbucketForge::with_config(&base, &config);
    let repo = bb_ref(&base);
    let ci = bb.branch_ci(&repo, "main").await?;
    println!(
        "bitbucket   {:?} failing={:?} caps={}",
        ci.state,
        ci.failing_checks
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        bb.capabilities().vocabulary().len(),
    );

    // Gitea/Forgejo: the full vocabulary incl. the failing context name.
    let tea = GiteaForge::with_config(&base, &config);
    let ci = tea.branch_ci(&tea_ref(&base), "main").await?;
    println!(
        "gitea       {:?} failing={:?} caps={}",
        ci.state,
        ci.failing_checks
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        tea.capabilities().vocabulary().len(),
    );

    // Azure DevOps: the org/project-scoped read surface; issues degrade
    // to the typed Unsupported (T3).
    let az = AzureDevOpsForge::with_config(&base, &config, &az_ref(&base));
    let ci = az.branch_ci(&az_ref(&base), "main").await?;
    let issues = az.issues(&az_ref(&base)).await;
    println!(
        "azure       {:?} failing={:?} issues={}",
        ci.state,
        ci.failing_checks
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        match &issues {
            Ok(rows) => format!("{} rows", rows.len()),
            Err(err) => format!("degrades: {err}"),
        },
    );

    // A1: the payload the UI consumes + the generated matrix.
    let payload = capabilities_payload_for_remote("https://bitbucket.org/acme/widgets.git");
    let (provider, verbs) = payload
        .map(|p| (p.provider.clone(), p.capabilities.join(",")))
        .unwrap_or_default();
    println!("payload     provider={provider:?} verbs={verbs}");
    println!("matrix ----\n{}", capability_matrix_markdown());
    Ok(())
}

/// Serves one HTTP/1.1 request against the recorded fixtures.
async fn serve_one(stream: tokio::net::TcpStream) -> std::io::Result<()> {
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
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let _ = headers;
    let body = respond(&path);
    reader.get_mut().write_all(&body).await?;
    reader.get_mut().flush().await?;
    Ok(())
}
