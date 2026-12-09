//! The M70 `learning.*` method handlers (`docs/milestones/M70.md`):
//! corrections, the settings list, alias delete, reset-learning and the
//! local export/import. Mechanical M1 A3 split from `methods.rs` (the
//! source-file budget); routed from `protocol_v2/mod.rs` like the
//! `methods::route_project` arm.

use super::{RouteOutcome, V2Error, params, response_envelope, result_envelope};
use crate::actors::daemon::RegistryHandle;
use braid_proto::v2::{
    LearningAliasRemoveParams, LearningAliasRemoveResult, LearningCorrectParams,
    LearningCorrectResult, LearningExportResult, LearningImportParams, LearningImportResult,
    LearningListResult, LearningResetResult, LearningUnpinParams, LearningUnpinResult,
};
use serde_json::Value;

/// The `learning.*` catalogue arm (M70 T1/T2/T3): one place, like the
/// project/worktree routing.
pub(crate) async fn route_learning(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
    registry: &RegistryHandle,
) -> Result<RouteOutcome, V2Error> {
    match method {
        "learning.correct" => {
            let p: LearningCorrectParams = params(raw_params)?;
            let result: LearningCorrectResult = registry
                .correction_set(&p.platform, &p.conversation_id, p.action)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "learning.unpin" => {
            let p: LearningUnpinParams = params(raw_params)?;
            let result: LearningUnpinResult = registry
                .correction_remove(&p.platform, &p.conversation_id)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "learning.list" => {
            let result: LearningListResult =
                registry.learning_list().await.map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "learning.alias_remove" => {
            let p: LearningAliasRemoveParams = params(raw_params)?;
            let result: LearningAliasRemoveResult = registry
                .alias_remove(&p.alias)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "learning.reset" => {
            let result: LearningResetResult =
                registry.learning_reset().await.map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "learning.export" => {
            let document = registry.learning_export().await.map_err(V2Error::from)?;
            result_envelope(v, id, &LearningExportResult { document })
        }
        "learning.import" => {
            let p: LearningImportParams = params(raw_params)?;
            let result: LearningImportResult = registry
                .learning_import(&p.document)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        // Unreachable: the router arm matches exactly these methods.
        _ => Ok(RouteOutcome::Close(response_envelope(v, id, Value::Null))),
    }
}
