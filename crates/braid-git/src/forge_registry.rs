//! The forge provider registry (M78 T3, `docs/milestones/M78.md`):
//! "Provider autodetection from remotes with per-host overrides in
//! config." A remote host maps onto a provider kind — `github.com` and GHES
//! hosts to the GitHub vocabulary, `gitlab.com` and self-managed GitLab
//! hosts to GitLab — and the M14 `[forge]` configuration section overrides
//! the autodetection per host, so a host named like one vendor but running
//! the other API resolves correctly.

use crate::forge::Forge;
use crate::forge_github::GithubForge;
use crate::forge_gitlab::GitlabForge;
use braid_model::config_v2::ForgeV2;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The provider vocabulary one host can answer with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgeProviderKind {
    /// The GitHub REST v3 vocabulary (github.com and GHES hosts, M73).
    GitHub,
    /// The GitLab REST v4 vocabulary (GitLab.com and self-managed, M78).
    GitLab,
}

/// One host's override: the provider kind plus an optional API-root
/// replacement (self-managed deployments behind different paths).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeHostOverride {
    pub provider: ForgeProviderKind,
    pub base: Option<String>,
}

/// The per-host override map the daemon fills from the `[forge]` config
/// section (INV-13: a `BTreeMap`, so the count is the config's own).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForgeHostOverrides {
    pub per_host: BTreeMap<String, ForgeHostOverride>,
}

impl ForgeHostOverrides {
    /// Converts the M14 `[forge]` section onto the registry map. Unknown
    /// provider vocabulary entries are skipped — never guessed (INV-15);
    /// an override naming no provider can still carry a base for its host.
    #[must_use]
    pub fn from_config_v2(config: &ForgeV2) -> Self {
        let mut per_host = BTreeMap::new();
        for (host, entry) in &config.overrides {
            let provider = match entry.provider.as_str() {
                "github" => ForgeProviderKind::GitHub,
                "gitlab" => ForgeProviderKind::GitLab,
                _ => continue,
            };
            per_host.insert(
                host.clone(),
                ForgeHostOverride {
                    provider,
                    base: entry.base.clone(),
                },
            );
        }
        Self { per_host }
    }
}

/// Autodetects the provider kind for `host` (T3): `gitlab.com` and any
/// host whose name labels it a GitLab instance resolve to GitLab, every
/// other host keeps the GitHub vocabulary; a per-host override wins.
#[must_use]
pub fn provider_kind_for_host(host: &str, overrides: &ForgeHostOverrides) -> ForgeProviderKind {
    if let Some(entry) = overrides.per_host.get(host) {
        return entry.provider;
    }
    if host == "gitlab.com"
        || host
            .split('.')
            .any(|label| label.eq_ignore_ascii_case("gitlab"))
    {
        ForgeProviderKind::GitLab
    } else {
        ForgeProviderKind::GitHub
    }
}

/// The API root for `host` (M78 T1 custom base URLs): an override's base
/// wins, then the per-vendor default — `api.github.com` for github.com,
/// `/api/v3` for GHES hosts (M73 T2) and `/api/v4` for GitLab.
#[must_use]
pub fn api_base_for_host(host: &str, overrides: &ForgeHostOverrides) -> String {
    if let Some(entry) = overrides.per_host.get(host)
        && let Some(base) = &entry.base
    {
        return base.trim_end_matches('/').to_string();
    }
    match provider_kind_for_host(host, overrides) {
        ForgeProviderKind::GitHub if host == "github.com" => "https://api.github.com".to_string(),
        ForgeProviderKind::GitHub => format!("https://{host}/api/v3"),
        ForgeProviderKind::GitLab => format!("https://{host}/api/v4"),
    }
}

/// Builds the provider one remote host answers with (T3 wire-up): the
/// autodetection plus per-host overrides decide the kind, and each provider
/// resolves its own credential chain (GitHub: M73 T4/M74; GitLab:
/// `GITLAB_TOKEN`/vault account). One instance per call — the worker's host
/// cache (INV-13) stays the reuse layer.
#[must_use]
pub fn forge_for_host(host: &str, overrides: &ForgeHostOverrides) -> Arc<dyn Forge> {
    let base = api_base_for_host(host, overrides);
    match provider_kind_for_host(host, overrides) {
        ForgeProviderKind::GitHub => Arc::new(GithubForge::new(&base)),
        ForgeProviderKind::GitLab => Arc::new(GitlabForge::new(&base)),
    }
}
