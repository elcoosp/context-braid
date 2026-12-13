//! M198 example (`docs/milestones/M198.md`): a self-contained local API
//! demo. It serves the stable REST surface over a Unix socket against a
//! deterministic in-process backend, then drives the documented
//! integration requests (health, workspaces, session detail, context
//! pack) through a raw HTTP-over-UDS client — the exact exchange a
//! Python/Node SDK performs — printing every request/response pair.
//!
//! Run with `cargo run -p braid-cli --example local_api_demo` — no
//! daemon installation, no macOS required. The `OpenAPI` document and the
//! SDKs come from the same route table:
//! `cargo run -p braid-cli -- local-api --print-openapi`.

use braid_cli::local_api::{LocalApiConfig, LocalApiServer, SCOPE_READ};
use braid_cli::mcp_server::{
    ArtifactSummary, McpBackend, McpToolError, SessionStatusSummary, WorkspaceSummary,
};
use std::io::{Read as _, Write as _};

/// A deterministic backend (the M24 pattern — no daemon, no macOS).
struct DemoBackend;

impl McpBackend for DemoBackend {
    fn list_workspaces(&self) -> Result<Vec<WorkspaceSummary>, McpToolError> {
        Ok(vec![WorkspaceSummary {
            repo_name: "context-braid".to_string(),
            repo_path: "/code/context-braid".to_string(),
            git_branch: "main".to_string(),
            dirty_files: 2,
            sessions: 1,
        }])
    }

    fn get_session_status(&self, session_ref: &str) -> Result<SessionStatusSummary, McpToolError> {
        if session_ref == "context-braid" {
            Ok(SessionStatusSummary {
                repo_name: "context-braid".to_string(),
                tab_ref: "chromium:1:10".to_string(),
                title: "braid the context".to_string(),
                url: "https://chat.example.com/c/1".to_string(),
                status: "working".to_string(),
                updated_at_ms: 1_760_000_000_000,
                is_focused: true,
            })
        } else {
            Err(McpToolError::new(
                "not_found",
                format!("no session matches {session_ref:?}"),
            ))
        }
    }

    fn build_context_pack(&self, repo_name: &str) -> Result<String, McpToolError> {
        Ok(format!("# Context pack: {repo_name}\n"))
    }

    fn list_artifacts(&self, limit: usize) -> Result<Vec<ArtifactSummary>, McpToolError> {
        Ok((0..limit.min(2))
            .map(|index| ArtifactSummary {
                id: format!("sha256-{index:032x}"),
                kind: "archive".to_string(),
                source: "chat.example.com".to_string(),
                size_bytes: 2048,
                created_at_ms: 1_760_000_000_000,
            })
            .collect())
    }

    fn focus_workspace(&self, repo_name: &str) -> Result<(), McpToolError> {
        let _ = repo_name;
        Ok(())
    }

    fn read_resource(&self, uri: &str) -> Result<String, McpToolError> {
        match uri {
            "braid://sessions" => {
                Ok(r#"[{"repo_name":"context-braid","status":"working"}]"#.to_string())
            }
            _ => Err(McpToolError::new(
                "not_found",
                format!("unknown resource: {uri}"),
            )),
        }
    }
}

/// One raw HTTP-over-UDS round trip (what the generated SDKs do).
fn request(sock: &std::os::unix::net::UnixStream, request: &str) -> anyhow::Result<String> {
    let mut stream = sock.try_clone()?;
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    Ok(response)
}

fn main() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "braid-local-api-demo-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&root)?;
    let sock_path = root.join("local-api.sock");

    let server = std::sync::Arc::new(LocalApiServer::new(
        DemoBackend,
        LocalApiConfig {
            scopes: vec![SCOPE_READ.to_string()],
            ..LocalApiConfig::default()
        },
    ));
    let listener = std::os::unix::net::UnixListener::bind(&sock_path)?;
    let _serve = std::thread::spawn({
        let server = std::sync::Arc::clone(&server);
        move || server.serve(&listener)
    });

    let sock = std::os::unix::net::UnixStream::connect(&sock_path)?;
    let exchanges: [(&str, &str); 4] = [
        (
            "the health probe every example starts with",
            "GET /v1/health HTTP/1.1\r\nHost: braid\r\n\r\n",
        ),
        (
            "the Node tool's listWorkspaces() / the Python SDK's get_workspaces()",
            "GET /v1/workspaces HTTP/1.1\r\nHost: braid\r\n\r\n",
        ),
        (
            "the per-session detail",
            "GET /v1/sessions/context-braid HTTP/1.1\r\nHost: braid\r\n\r\n",
        ),
        (
            "the context-pack POST",
            "POST /v1/packs HTTP/1.1\r\nHost: braid\r\nContent-Type: application/json\r\nContent-Length: 26\r\n\r\n{\"repo\":\"context-braid\"}\r\n",
        ),
    ];
    for (label, request_text) in exchanges {
        println!("client > {label}\n  {request_text:?}");
        println!("server > {}\n", request(&sock, request_text)?);
    }
    println!(
        "demo root (left in place for inspection): {}",
        root.display()
    );
    Ok(())
}
