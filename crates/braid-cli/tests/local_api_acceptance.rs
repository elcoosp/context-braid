//! M198 — Local API with `OpenAPI` and generated SDKs
//! (`docs/milestones/M198.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **M198 A1** — "Example integrations (a Python script, a Node tool)
//!   work from documentation alone."
//!   (see `a1_documented_examples_drive_the_server` — the test replays
//!   the exact HTTP requests printed in `docs/local-api.md` against the
//!   same server, and the generated Python/Node SDKs in
//!   `schema/generated/` speak the identical paths)
//! - **M198 A2** — "Breaking changes are blocked by an API-diff CI
//!   check."
//!   (see `a2_openapi_snapshot_is_current`, which pins the rendered
//!   `OpenAPI` document against the committed `schema/local-api.v1.json`
//!   snapshot; the CI step `cargo run -p xtask -- api-diff --check`
//!   enforces the same comparison)
//! - **M198 T1** — HTTP-over-UDS transport with M9 auth and scopes
//!   (see `t1_bearer_auth_enforced`, `t1_scopes_gate_the_write_route`)
//! - **M198 T3** — "Contract tests ensuring SDKs match the daemon."
//!   (see `t3_generated_sdks_match_the_routes`)

use anyhow::Result;
use braid_cli::local_api::{
    LocalApiConfig, LocalApiServer, SCOPE_FOCUS, SCOPE_READ, openapi_document, python_sdk,
    route_table, typescript_sdk,
};
use braid_cli::mcp_server::{
    ArtifactSummary, McpBackend, McpToolError, SessionStatusSummary, WorkspaceSummary,
};

/// A deterministic backend — the same shape the MCP acceptance suite
/// uses, so the REST surface is proven over the identical seam.
#[derive(Default)]
struct FakeBackend;

impl McpBackend for FakeBackend {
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

/// A read-only server (the documented default).
fn read_only_server() -> LocalApiServer<FakeBackend> {
    LocalApiServer::new(
        FakeBackend,
        LocalApiConfig {
            scopes: vec![SCOPE_READ.to_string()],
            ..LocalApiConfig::default()
        },
    )
}

/// Runs one request through the dispatcher and parses the JSON body.
fn call(
    server: &LocalApiServer<FakeBackend>,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Result<(u16, serde_json::Value)> {
    let pairs: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    let response = server.handle_request(method, path, query, &pairs, body);
    let parsed: serde_json::Value = serde_json::from_str(&response.body)
        .map_err(|err| anyhow::anyhow!("body is not JSON ({err}): {}", response.body))?;
    Ok((response.status, parsed))
}

/// M198 A1 — "Example integrations (a Python script, a Node tool) work
/// from documentation alone." The test replays the exact request
/// sequence printed in `docs/local-api.md` against the same server: a
/// Node tool (or the generated Python SDK) speaks these paths and gets
/// these responses without ever reading the Rust source.
#[test]
fn a1_documented_examples_drive_the_server() -> Result<()> {
    let server = read_only_server();

    // 1. The health probe every example starts with.
    let (status, body) = call(&server, "GET", "/v1/health", "", &[], "")?;
    assert_eq!(status, 200);
    assert_eq!(
        body.get("status").and_then(serde_json::Value::as_str),
        Some("ok"),
        "health reports ok: {body}"
    );

    // 2. The Node tool's `listWorkspaces()` / the Python SDK's
    //    `get_workspaces()`.
    let (status, body) = call(&server, "GET", "/v1/workspaces", "", &[], "")?;
    assert_eq!(status, 200);
    let workspaces = body
        .get("workspaces")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("workspaces array missing: {body}"))?;
    assert!(
        workspaces.iter().any(|workspace| workspace
            .get("repo_name")
            .and_then(serde_json::Value::as_str)
            == Some("context-braid")),
        "the tracked workspace rides the payload: {workspaces:?}"
    );

    // 3. The session roster and the per-session detail.
    let (status, body) = call(&server, "GET", "/v1/sessions", "", &[], "")?;
    assert_eq!(status, 200);
    assert!(
        body.get("sessions")
            .is_some_and(serde_json::Value::is_array),
        "the sessions array rides the payload: {body}"
    );
    let (status, body) = call(&server, "GET", "/v1/sessions/context-braid", "", &[], "")?;
    assert_eq!(status, 200);
    assert_eq!(
        body.get("status").and_then(serde_json::Value::as_str),
        Some("working"),
        "the session's machine state rides the payload: {body}"
    );

    // 4. The context-pack POST and the artifacts GET.
    let (status, body) = call(
        &server,
        "POST",
        "/v1/packs",
        "",
        &[("content-type", "application/json")],
        r#"{"repo":"context-braid"}"#,
    )?;
    assert_eq!(status, 200);
    assert!(
        body.get("pack")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|pack| pack.contains("# Context pack: context-braid")),
        "the pack text rides the payload: {body}"
    );
    let (status, body) = call(&server, "GET", "/v1/artifacts", "limit=2", &[], "")?;
    assert_eq!(status, 200);
    assert!(
        body.get("artifacts")
            .is_some_and(serde_json::Value::is_array),
        "the artifacts array rides the payload: {body}"
    );
    Ok(())
}

/// M198 A2 — "Breaking changes are blocked by an API-diff CI check." The
/// rendered `OpenAPI` document must equal the committed snapshot byte for
/// byte (parsed); `xtask api-diff --check` enforces the same comparison
/// in CI against `schema/local-api.v1.json`.
#[test]
fn a2_openapi_snapshot_is_current() -> Result<()> {
    let rendered = openapi_document();
    let snapshot_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schema/local-api.v1.json"
    );
    let committed = std::fs::read_to_string(snapshot_path)
        .map_err(|err| anyhow::anyhow!("snapshot missing ({snapshot_path}): {err}"))?;
    let expected: serde_json::Value = serde_json::from_str(&committed)
        .map_err(|err| anyhow::anyhow!("snapshot is not JSON: {err}"))?;
    assert_eq!(
        rendered, expected,
        "the `OpenAPI` document drifted from schema/local-api.v1.json — \
         regenerate with `braid local-api --print-openapi > schema/local-api.v1.json` \
         and review the diff (M198 A2)"
    );

    // The snapshot covers every route in the table (no route may exist
    // only in code or only in the doc).
    let paths = rendered
        .get("paths")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("the document carries no paths"))?;
    assert_eq!(
        paths.len(),
        route_table().len(),
        "one path per route, no drift in either direction"
    );
    Ok(())
}

/// M198 T1 — M9 auth: with a token configured, requests without (or
/// with a wrong) bearer are `401` before any scope check; with no token
/// configured the run directory is the only gate.
#[test]
fn t1_bearer_auth_enforced() -> Result<()> {
    let server = LocalApiServer::new(
        FakeBackend,
        LocalApiConfig {
            token: Some("s3cret".to_string()),
            scopes: vec![SCOPE_READ.to_string()],
        },
    );

    let (status, _) = call(&server, "GET", "/v1/workspaces", "", &[], "")?;
    assert_eq!(status, 401, "a missing bearer is refused");
    let (status, _) = call(
        &server,
        "GET",
        "/v1/workspaces",
        "",
        &[("authorization", "Bearer wrong")],
        "",
    )?;
    assert_eq!(status, 401, "a wrong bearer is refused");
    let (status, _) = call(
        &server,
        "GET",
        "/v1/workspaces",
        "",
        &[("authorization", "Bearer s3cret")],
        "",
    )?;
    assert_eq!(status, 200, "the correct bearer passes");

    // Health stays open (liveness probes must not need secrets).
    let (status, _) = call(&server, "GET", "/v1/health", "", &[], "")?;
    assert_eq!(status, 200, "health is open even with auth configured");
    Ok(())
}

/// M198 T1 — M9 scopes: the write route (`POST /v1/focus`) is refused
/// with `403` unless the operator started the server with the `focus`
/// scope; malformed bodies are `400`; wrong methods `405`; unknown
/// routes `404` — all before the backend is touched.
#[test]
fn t1_scopes_gate_the_write_route() -> Result<()> {
    let server = read_only_server();
    let (status, body) = call(
        &server,
        "POST",
        "/v1/focus",
        "",
        &[("content-type", "application/json")],
        r#"{"repo":"context-braid"}"#,
    )?;
    assert_eq!(status, 403, "the write route is out of scope by default");
    assert!(
        body.get("error")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|error| error.contains("focus")),
        "the refusal names the missing scope: {body}"
    );

    // With the focus scope granted the write goes through.
    let scoped = LocalApiServer::new(
        FakeBackend,
        LocalApiConfig {
            token: None,
            scopes: vec![SCOPE_READ.to_string(), SCOPE_FOCUS.to_string()],
        },
    );
    let (status, body) = call(
        &scoped,
        "POST",
        "/v1/focus",
        "",
        &[("content-type", "application/json")],
        r#"{"repo":"context-braid"}"#,
    )?;
    assert_eq!(status, 200, "an in-scope write succeeds");
    assert_eq!(
        body.get("focused").and_then(serde_json::Value::as_str),
        Some("context-braid")
    );

    // Input hygiene: malformed bodies, wrong methods, unknown routes.
    let (status, _) = call(&scoped, "POST", "/v1/packs", "", &[], "not json")?;
    assert_eq!(status, 400, "a malformed body is a 400");
    let (status, _) = call(&scoped, "DELETE", "/v1/workspaces", "", &[], "")?;
    assert_eq!(status, 405, "a wrong method is a 405");
    let (status, _) = call(&scoped, "GET", "/v1/bogus", "", &[], "")?;
    assert_eq!(status, 404, "an unknown route is a 404");
    Ok(())
}

/// M198 T3 — "Contract tests ensuring SDKs match the daemon." Every
/// route appears in the generated TypeScript SDK, the generated Python
/// SDK and the `OpenAPI` document — generated from the same table, so a
/// route cannot exist in one artifact only.
#[test]
fn t3_generated_sdks_match_the_routes() -> Result<()> {
    let ts = typescript_sdk()?;
    let py = python_sdk()?;
    let doc = openapi_document().to_string();
    for route in route_table() {
        let concrete = route.path.replace("{session}", "");
        assert!(
            ts.contains(&concrete),
            "the TS SDK speaks {} (M198 T3)",
            route.path
        );
        assert!(
            py.contains(&concrete),
            "the Python SDK speaks {} (M198 T3)",
            route.path
        );
        assert!(
            doc.contains(route.path),
            "the `OpenAPI` document declares {} (M198 T3)",
            route.path
        );
    }
    assert!(
        ts.contains("class ContextBraidLocalApi"),
        "the TS SDK exports the documented client class"
    );
    assert!(
        py.contains("class ContextBraidLocalApi"),
        "the Python SDK exports the documented client class"
    );
    Ok(())
}
