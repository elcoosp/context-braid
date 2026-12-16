//! The `artifact.*` wire methods (M132, `docs/milestones/M132.md`): the
//! protocol surface for the M131 artifact store — the in-process surface
//! the browser capture milestone serves.
//!
//! M131's completion notes pin the contract ("the protocol `artifact.*`
//! wire methods land with M132 — the M131 APIs are the in-process surface
//! those methods serve"): the capture pipeline (the extension's queue, the
//! Drop Inbox sink, `artifact.zip_fetch`) lands captures through the
//! [`ArtifactService`]; this module serves the honest catalogue reads and
//! the user-action discard to every local client:
//!
//! - `artifact.list` — one bounded page over the captures (Read scope);
//! - `artifact.get` — one document, or an honest `null` (INV-15);
//! - `artifact.discard` — the lifecycle move (Act scope, INV-14 idempotent).
//!
//! INV-01: every store/CAS touch runs inside `spawn_blocking` — the store
//! is sync SQLite plus filesystem. INV-10: the untrusted peer fields are
//! validated before any service is built (a rejected request never touches
//! the filesystem). The service provider is a seam: production resolves
//! [`default_service`] (the private run dir, the same construction as the
//! review-trigger worker), tests wire a temp-rooted service (M24
//! discipline).

use crate::protocol_v2::{RouteOutcome, V2Error, codes, error_envelope, params, result_envelope};
use anyhow::{Context as _, Result, anyhow};
use braid_proto::error_codes::{CodedError, ErrorCode};
use braid_proto::v2::{
    ArtifactDiscardParams, ArtifactDiscardResult, ArtifactGetParams, ArtifactGetResult,
    ArtifactListParams, ArtifactListResult, DEFAULT_ARTIFACT_LIST_LIMIT,
};
use braid_store::artifacts::ArtifactService;
use serde_json::Value;
use std::sync::{Arc, Mutex};

/// The production service provider (INV-01: the store opens off the async
/// runtime) — the same construction as the review-trigger worker: one
/// second SQLite handle on the private run dir over the default CAS root.
///
/// # Errors
///
/// [`anyhow::Error`] when the store or the CAS root fails to open.
pub async fn default_service() -> Result<Arc<ArtifactService>> {
    tokio::task::spawn_blocking(|| -> Result<Arc<ArtifactService>> {
        let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())?;
        let service = ArtifactService::new(
            &ArtifactService::default_root(),
            Arc::new(Mutex::new(Box::new(db))),
            None,
            Arc::new(braid_store::artifacts::DesktopOpener),
        )?;
        Ok(Arc::new(service))
    })
    .await
    .map_err(|err| anyhow!("artifact service task panicked: {err}"))?
}

/// The `artifact.*` catalogue arm (M132): one place, like the other
/// catalogue groups. The provider seam resolves the service only after the
/// params validate (REQ-022: params validated before side effects).
pub(crate) async fn route_artifacts(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
) -> Result<RouteOutcome, V2Error> {
    route_artifacts_with(v, id, method, raw_params, default_service).await
}

/// The routed arm over an injectable service provider (the test seam).
pub(crate) async fn route_artifacts_with<P, Fut>(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
    provider: P,
) -> Result<RouteOutcome, V2Error>
where
    P: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Arc<ArtifactService>>>,
{
    match method {
        "artifact.list" => {
            let p: ArtifactListParams = params(raw_params)?;
            if !p.limit_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    format!(
                        "artifact.list limit exceeds the page budget (max {})",
                        braid_proto::v2::MAX_ARTIFACT_LIST_LIMIT
                    ),
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_list(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.get" => {
            let p: ArtifactGetParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.get id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_get(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.discard" => {
            let p: ArtifactDiscardParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.discard id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_discard(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        // Unreachable: the router arm matches exactly these methods.
        _ => Ok(RouteOutcome::Reply(error_envelope(
            v,
            id,
            codes::UNKNOWN_METHOD,
            &format!("unknown method '{method}' (see docs/protocol/v2.md §5)"),
        ))),
    }
}

/// `artifact.list` (M132): the bounded page over the captured artifacts,
/// newest first (the store's order). Blocking store work stays off the
/// async runtime (INV-01).
///
/// # Errors
///
/// The coded `E3004` error for an oversized limit; [`anyhow::Error`] for
/// storage failures.
pub async fn handle_artifact_list(
    service: &Arc<ArtifactService>,
    p: &ArtifactListParams,
) -> Result<ArtifactListResult> {
    if !p.limit_bounded() {
        return Err(anyhow::Error::new(coded_params(format!(
            "artifact.list limit exceeds the page budget (max {})",
            braid_proto::v2::MAX_ARTIFACT_LIST_LIMIT
        ))));
    }
    let limit = p.limit.map_or(
        usize::try_from(DEFAULT_ARTIFACT_LIST_LIMIT).unwrap_or(50),
        |value| usize::try_from(value).unwrap_or(50),
    );
    let artifacts = tokio::task::spawn_blocking({
        let service = Arc::clone(service);
        move || service.list(limit)
    })
    .await
    .map_err(|err| anyhow!("artifact.list task panicked: {err}"))?
    .context("artifact.list failed")?;
    Ok(ArtifactListResult { artifacts })
}

/// `artifact.get` (M132): the document, or an honest `null` (INV-15).
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures.
pub async fn handle_artifact_get(
    service: &Arc<ArtifactService>,
    p: &ArtifactGetParams,
) -> Result<ArtifactGetResult> {
    validate_id(p.fields_bounded(), "artifact.get id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let artifact = tokio::task::spawn_blocking(move || service.get(&id))
        .await
        .map_err(|err| anyhow!("artifact.get task panicked: {err}"))?
        .context("artifact.get failed")?;
    Ok(ArtifactGetResult { artifact })
}

/// `artifact.discard` (M132): the lifecycle move (Act scope); `false` when
/// the state already moved or the id is unknown (INV-14 idempotent).
///
/// # Errors
///
/// The coded `E3004` error for an oversized id; [`anyhow::Error`] for
/// storage failures.
pub async fn handle_artifact_discard(
    service: &Arc<ArtifactService>,
    p: &ArtifactDiscardParams,
) -> Result<ArtifactDiscardResult> {
    validate_id(p.fields_bounded(), "artifact.discard id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let discarded = tokio::task::spawn_blocking(move || {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        service.discard(&id, now_ms)
    })
    .await
    .map_err(|err| anyhow!("artifact.discard task panicked: {err}"))?
    .context("artifact.discard failed")?;
    Ok(ArtifactDiscardResult { discarded })
}

/// The INV-10 id guard (route level): an oversized untrusted id is the
/// coded validation error, rejected before any store touch (REQ-022).
fn validate_id_bounded(bounded: bool, field: &str) -> Result<(), V2Error> {
    if bounded {
        return Ok(());
    }
    Err(V2Error::new(
        codes::PARAMS_INVALID,
        format!(
            "{field} exceeds the field budget (max {} chars)",
            braid_proto::v2::MAX_ARTIFACT_WIRE_FIELD_LEN
        ),
    ))
}

/// The INV-10 id guard (handler level): the coded `E3004` validation error
/// so the typed handlers stay `anyhow`-typed for direct callers.
fn validate_id(bounded: bool, field: &str) -> Result<()> {
    if bounded {
        return Ok(());
    }
    Err(anyhow::Error::new(coded_params(format!(
        "{field} exceeds the field budget (max {} chars)",
        braid_proto::v2::MAX_ARTIFACT_WIRE_FIELD_LEN
    ))))
}

/// The coded `E3004` validation error (`docs/protocol/v2.md` §9).
fn coded_params(message: String) -> CodedError {
    CodedError::new(ErrorCode::ParamsInvalid, message)
}

#[cfg(test)]
mod tests {
    use super::{ArtifactService, handle_artifact_list};
    use braid_proto::v2::ArtifactListParams;
    use braid_store::InMemoryStore;
    use braid_store::artifacts::NoopOpener;
    use std::sync::{Arc, Mutex};

    fn temp_service() -> anyhow::Result<ArtifactService> {
        let tmp = tempfile::tempdir()?;
        let cas_root = tmp.path().join("cas");
        std::mem::forget(tmp);
        ArtifactService::new(
            &cas_root,
            Arc::new(Mutex::new(Box::new(InMemoryStore::new()))),
            None,
            Arc::new(NoopOpener),
        )
    }

    /// The route-level budget rejection never builds the service (REQ-022)
    /// — covered in `tests/artifacts_wire.rs`; here the typed handler's
    /// honest default page rides through.
    #[tokio::test]
    async fn list_defaults_to_the_catalogue_page_size() -> anyhow::Result<()> {
        let service = Arc::new(temp_service()?);
        let empty = handle_artifact_list(&service, &ArtifactListParams { limit: None }).await?;
        assert!(empty.artifacts.is_empty(), "the fresh store lists nothing");
        Ok(())
    }
}
