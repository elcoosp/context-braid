//! Protocol v2 server core (`docs/milestones/M7.md` T1/T3): the envelope
//! router keyed by method with typed handlers, the error-to-envelope mapper,
//! the `session.open` handshake, the codec-level decoder and the v1
//! compatibility shim ([`shim`]).
//!
//! Contracts come from the M5 spec (`docs/protocol/v2.md`): the REQ-xxx ids
//! cited in doc comments are its §10 conformance checklist — the M7 test
//! oracle. Everything here is transport-agnostic: `server::serve_v2` owns the
//! per-connection framing (newline-delimited JSON, REQ-041 frame limit).

// Mechanical M1 A3 split from mod.rs (source-file budget); re-exported through the original module.

use super::{
    RouteOutcome, V2Conn, V2Error, V2Session, capabilities, codes, error_envelope, params,
    response_envelope, result_envelope,
};
use braid_proto::v2::SessionPingResult;
use serde_json::Value;
use std::sync::atomic::Ordering;

/// The `asp.report` arm (M54 T2): bounds → location hint → registry upsert,
/// one session per peer-uid budget.
pub(crate) async fn route_asp_report(
    v: u16,
    id: &str,
    raw_params: &Value,
    conn: &V2Conn,
) -> Result<RouteOutcome, V2Error> {
    let p: braid_proto::v2::AspReportParams = params(raw_params)?;
    let repo = resolve_repo_hint(&p)?;
    let result = conn
        .registry
        .asp_report(p, repo, conn.peer_uid)
        .await
        .map_err(V2Error::from)?;
    result_envelope(v, id, &result)
}

/// Resolves the report's optional location hint (M54 T1): an explicit `repo`
/// wins, else `cwd` resolves through the nearest git root (the M53 resolver
/// seam, `docs/milestones/M53.md`). Bad paths are `E3004` rejections before
/// any side effect (REQ-022); the resolution itself stays out of the actor
/// (INV-01) — the registry receives a ready repo path.
pub(crate) fn resolve_repo_hint(
    params: &braid_proto::v2::AspReportParams,
) -> Result<Option<std::path::PathBuf>, V2Error> {
    let hint = params.repo.as_ref().or(params.cwd.as_ref());
    let Some(raw) = hint else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(raw);
    if !path.is_dir() {
        return Err(V2Error::new(
            codes::PARAMS_INVALID,
            format!("asp.report: the location hint '{raw}' is not an existing directory"),
        ));
    }
    if params.repo.is_some() {
        return Ok(Some(path));
    }
    Ok(braid_model::discovery::git_root_containing(&path))
}

/// `session.open` (§4): negotiation + role registration (REQ-012/REQ-013).
pub(crate) async fn route_session_open(
    v: u16,
    id: &str,
    raw_params: &Value,
    session: &mut V2Session,
    conn: &V2Conn,
) -> Result<RouteOutcome, V2Error> {
    let p: braid_proto::v2::SessionOpenParams = params(raw_params)?;
    if !p.accept.is_empty() && !p.accept.iter().any(|a| a == "v2") {
        return Err(V2Error::new(
            codes::VERSION_UNSUPPORTED,
            "client does not accept protocol v2",
        ));
    }
    session.open = true;
    session.role = Some(p.role);
    result_envelope(v, id, &capabilities(conn.session, conn.clock.as_ref()))
}

/// `session.ping` (REQ-015/REQ-023): idempotent heartbeat answer.
pub(crate) async fn route_session_ping(
    v: u16,
    id: &str,
    conn: &V2Conn,
) -> Result<RouteOutcome, V2Error> {
    conn.heartbeat_misses.store(0, Ordering::Relaxed);
    let result = SessionPingResult {
        server_time_ms: conn.clock.now_millis(),
    };
    result_envelope(v, id, &result)
}
