//! Client-side [`RegistryHandle`] methods (M71/M72 additions). Mechanical
//! M1 A3 split: the typed-call surface moves here so `actors/daemon.rs`
//! stays under the source-file budget (`docs/milestones/M1.md` A3); the
//! impl block is the same trait-free inherent impl, so every path
//! (`braid_daemon::RegistryHandle::…`) is unchanged.

use crate::actors::daemon::RegistryHandle;
use crate::actors::registry::RegistryMsg;
use anyhow::Result;

impl RegistryHandle {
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

    /// M72 A3: the snapshot actor's pull of the uniform summaries.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unavailable.
    pub async fn sessions_snapshot(&self) -> Result<Vec<braid_proto::v2::SessionSummary>> {
        self.call(|reply| RegistryMsg::SessionsSnapshot { reply })
            .await
    }
}
