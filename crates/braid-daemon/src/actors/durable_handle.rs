//! The M13 durable-state surface of [`RegistryHandle`] (`docs/milestones/
//! M13.md`): tab-close eviction, browser-restart epochs and the store flush
//! barrier. Split from `daemon.rs` so every file stays under the M1 A3
//! source budget.

use crate::actors::daemon::RegistryHandle;
use crate::actors::registry::RegistryMsg;
use anyhow::Result;

impl RegistryHandle {
    /// M13 T1: evicts one closed tab's session, payload and binding.
    /// `profile_id` scopes the eviction to the owning profile (M46 T1).
    pub async fn tab_closed(
        &self,
        browser: String,
        profile_id: String,
        window_id: i64,
        tab_id: i64,
    ) {
        let _ = self
            .call(|reply| RegistryMsg::TabClosed {
                browser,
                profile_id,
                window_id,
                tab_id,
                reply,
            })
            .await;
    }

    /// M13 A3: bumps the browser's session epoch after a browser restart so
    /// reused tab ids cannot inherit stale bindings. M46 T1: the epoch is
    /// per `(browser, profile)`; sibling profiles restart independently.
    pub async fn browser_restarted(&self, browser: String, profile_id: String) {
        let _ = self
            .call(|reply| RegistryMsg::BrowserRestarted {
                browser,
                profile_id,
                reply,
            })
            .await;
    }

    /// M13 T2 test/operator seam: completes after every queued durable mirror
    /// batch reached the store.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor or the effects executor is
    /// unavailable.
    pub async fn flush_store(&self) -> Result<()> {
        self.call(|reply| RegistryMsg::FlushStore { reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }
}

impl RegistryHandle {
    /// M14 T3: applies a reloaded layered configuration. Returns whether it
    /// differed from the live config (self-write detection for the watcher).
    pub async fn apply_reloaded_config(&self, config: braid_model::BraidConfig) -> bool {
        self.call(|reply| RegistryMsg::ApplyReloadedConfig { config, reply })
            .await
            .unwrap_or(false)
    }

    /// M209 T3 + M14 T3: swaps the live remote-host trust policy so the
    /// forwarded-socket ingress consults the reloaded `[remote]` registry on
    /// the next frame (no listener restart). Returns whether the policy
    /// pointer differed from the live one.
    pub async fn apply_remote_hosts(
        &self,
        policy: std::sync::Arc<dyn braid_model::remote_host::RemoteHostPolicy>,
    ) -> bool {
        self.call(|reply| RegistryMsg::ApplyRemoteHosts { policy, reply })
            .await
            .unwrap_or(false)
    }

    /// M190 T3 + M14 T3: swaps the live `[matching].embedding_signal`
    /// opt-in so the next dashboard assembly attaches (or drops) the
    /// vocabulary-embedding channel (no restart). Returns whether the
    /// flag differed from the live one.
    pub async fn apply_match_embedding_policy(&self, enabled: bool) -> bool {
        self.call(|reply| RegistryMsg::ApplyMatchEmbeddingPolicy { enabled, reply })
            .await
            .unwrap_or(false)
    }
}
