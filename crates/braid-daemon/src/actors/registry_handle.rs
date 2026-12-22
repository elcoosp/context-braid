//! Client-side [`RegistryHandle`] methods (M71/M72 additions). Mechanical
//! M1 A3 split: the typed-call surface moves here so `actors/daemon.rs`
//! stays under the source-file budget (`docs/milestones/M1.md` A3); the
//! impl block is the same trait-free inherent impl, so every path
//! (`braid_daemon::RegistryHandle::…`) is unchanged.

use crate::actors::daemon::RegistryHandle;
use crate::actors::registry::RegistryMsg;
use anyhow::Result;
use std::path::PathBuf;

impl RegistryHandle {
    /// M96 slice 3 (`docs/milestones/M96.md` T4: "Import/export settings;
    /// reset."): lands one loader-parsed, validate-clean config document —
    /// `config.import` and `config.reset` both ride this write seam. The
    /// actor persists the document verbatim to the session-pinned user
    /// file (the describe's read-back file; `None` falls back to the
    /// registry's own path, then the platform default) and applies the
    /// projection live, the way the M14 reload does — no restart (A2).
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the durable
    /// write failed.
    pub async fn import_config_document(
        &self,
        config: braid_model::config_v2::ConfigV2,
        document: String,
        path: Option<PathBuf>,
    ) -> Result<Vec<String>> {
        self.call(|reply| RegistryMsg::ConfigDocument {
            config: Box::new(config),
            document,
            path,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M71 T2 (`docs/milestones/M71.md`): upserts one validated project
    /// group (create or edit) and persists the mirror through the effects
    /// executor (T4).
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the group was
    /// rejected (invalid, or the directory cap reached — INV-13).
    pub async fn set_project(&self, group: braid_model::ProjectGroup) -> Result<()> {
        self.call(|reply| RegistryMsg::ProjectSet { group, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M71 T2: removes one project group; `false` when the name was unknown.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the handler
    /// rejected the request.
    pub async fn remove_project(&self, name: &str) -> Result<bool> {
        self.call(|reply| RegistryMsg::ProjectRemove {
            name: name.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M71 A1: the project mute cascade — arms (or clears, `0`) every
    /// member repo's window and reports the per-member results.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the project is
    /// unknown (the coded `E3004` params rejection).
    pub async fn project_mute(
        &self,
        name: &str,
        duration_ms: u64,
    ) -> Result<braid_proto::v2::ProjectMuteResult> {
        self.call(|reply| RegistryMsg::ProjectMute {
            name: name.to_string(),
            duration_ms,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M71 T2: lists the groups, sorted by name.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn list_projects(&self) -> Result<Vec<braid_model::ProjectGroup>> {
        self.call(|reply| RegistryMsg::ProjectList { reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M71 T1: the deterministic group suggestions over the catalogue.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn suggest_projects(&self) -> Result<Vec<braid_model::ProjectGroup>> {
        self.call(|reply| RegistryMsg::ProjectSuggest { reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }
}

impl RegistryHandle {
    /// M72 T4 (`docs/milestones/M72.md`): lists the session summaries with
    /// optional kind/status filters (the uniform dashboard shape, A3).
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn session_list(
        &self,
        kind: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<braid_proto::v2::SessionSummary>> {
        self.call(|reply| RegistryMsg::SessionList {
            kind: kind.map(str::to_string),
            status: status.map(str::to_string),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M72 T4: one session by id; `Ok(None)` is honest absence.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn session_get(&self, id: &str) -> Result<Option<braid_proto::v2::SessionSummary>> {
        self.call(|reply| RegistryMsg::SessionGet {
            id: id.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M72 T4: archives one session; `false` when the id was unknown.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn session_archive(&self, id: &str) -> Result<bool> {
        self.call(|reply| RegistryMsg::SessionArchive {
            id: id.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M95 T1: the bounded turn timeline (completed ring + open turn);
    /// `Ok(_)` with empty turns is honest absence.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn session_timeline(
        &self,
        id: &str,
        limit: Option<u32>,
    ) -> Result<braid_proto::v2::SessionTimelineResult> {
        self.call(|reply| RegistryMsg::SessionTimeline {
            id: id.to_string(),
            limit,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M72 A3: the snapshot actor's pull of the uniform summaries.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn sessions_snapshot(&self) -> Result<Vec<braid_proto::v2::SessionSummary>> {
        self.call(|reply| RegistryMsg::SessionsSnapshot { reply })
            .await
    }

    /// M70 T1 (`docs/milestones/M70.md`): applies one user correction
    /// (pin / not-repo-X / ignore) and persists the mirror (the T2 alias
    /// feed rides along when the conversation is live).
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the params were
    /// rejected (the coded `E3003` params rejection).
    pub async fn correction_set(
        &self,
        platform: &str,
        conversation_id: &str,
        action: braid_model::corrections::CorrectionAction,
    ) -> Result<braid_proto::v2::LearningCorrectResult> {
        self.call(|reply| RegistryMsg::CorrectionSet {
            platform: platform.to_string(),
            conversation_id: conversation_id.to_string(),
            action,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M70 T1: removes one conversation's correction (the unpin action);
    /// `false` when the conversation was never corrected.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the params were
    /// rejected.
    pub async fn correction_remove(
        &self,
        platform: &str,
        conversation_id: &str,
    ) -> Result<braid_proto::v2::LearningUnpinResult> {
        self.call(|reply| RegistryMsg::CorrectionRemove {
            platform: platform.to_string(),
            conversation_id: conversation_id.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M70 T2/T3: the settings data — every stored correction and every
    /// learned alias.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn learning_list(&self) -> Result<braid_proto::v2::LearningListResult> {
        self.call(|reply| RegistryMsg::LearningList { reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M70 T2: deletes one learned alias; `false` when never learned.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the params were
    /// rejected.
    pub async fn alias_remove(
        &self,
        alias: &str,
    ) -> Result<braid_proto::v2::LearningAliasRemoveResult> {
        self.call(|reply| RegistryMsg::LearningAliasRemove {
            alias: alias.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M70 T3: reset-learning — drops every correction and alias.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn learning_reset(&self) -> Result<braid_proto::v2::LearningResetResult> {
        self.call(|reply| RegistryMsg::LearningReset { reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M70 T3/A3: the local export document (corrections + aliases +
    /// project groups) — no network type anywhere in the surface.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn learning_export(&self) -> Result<String> {
        self.call(|reply| RegistryMsg::LearningExport { reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M70 T3: imports an export document (merge) and reports the
    /// per-family counts.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the document is
    /// not a valid learning export (`E3003`).
    pub async fn learning_import(
        &self,
        document: &str,
    ) -> Result<braid_proto::v2::LearningImportResult> {
        self.call(|reply| RegistryMsg::LearningImport {
            document: document.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }
}

impl RegistryHandle {
    /// M182 (`docs/milestones/M182.md`): the honest loop status for one
    /// branch (the `ci_loop.status` explain surface — decision, attempts,
    /// cooldown, pending proposal).
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the branch
    /// exceeds the field budgets (`E3004`).
    pub async fn ci_loop_status(
        &self,
        branch: &str,
    ) -> Result<braid_proto::v2::CiLoopStatusResult> {
        self.call(|reply| RegistryMsg::CiLoopStatus {
            branch: branch.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M182 T1: binds a branch to the agent session (and the optional §7
    /// push target) the pack is delivered to.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the params
    /// exceed the field budgets (`E3004`).
    pub async fn ci_loop_bind(&self, params: braid_proto::v2::CiLoopBindParams) -> Result<()> {
        self.call(|reply| RegistryMsg::CiLoopBind { params, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M182 A1: confirms the pending proposal and delivers the pack (the
    /// §7 `deliver_context` push when a target was bound).
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or nothing is
    /// pending (`E3004`).
    pub async fn ci_loop_confirm(
        &self,
        branch: &str,
    ) -> Result<braid_proto::v2::CiLoopConfirmResult> {
        self.call(|reply| RegistryMsg::CiLoopConfirm {
            branch: branch.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M182 T2: hits the stop switch for one branch.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn ci_loop_stop(&self, branch: &str) -> Result<()> {
        self.call(|reply| RegistryMsg::CiLoopStop {
            branch: branch.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M182 T2: clears the stop switch for one branch.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn ci_loop_resume(&self, branch: &str) -> Result<()> {
        self.call(|reply| RegistryMsg::CiLoopResume {
            branch: branch.to_string(),
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M184 (`docs/milestones/M184.md`): folds one prompt-hook report
    /// through the command tracker; the honest ack answers whether the
    /// A2 notification was raised.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable or the params
    /// exceed the field budgets (`E3004`).
    pub async fn shell_report(
        &self,
        params: braid_proto::v2::ShellReportParams,
    ) -> Result<braid_proto::v2::ShellReportResult> {
        self.call(|reply| RegistryMsg::ShellReport { params, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }
}
