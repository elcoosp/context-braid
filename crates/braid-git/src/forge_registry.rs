//! The forge provider registry (M78 T3, `docs/milestones/M78.md`):
//! "Provider autodetection from remotes with per-host overrides in
//! config." A remote host maps onto a provider kind — `github.com` and GHES
//! hosts to the GitHub vocabulary, `gitlab.com` and self-managed GitLab
//! hosts to GitLab, and since M79 (`docs/milestones/M79.md`)
//! `bitbucket.org`, gitea/forgejo-labelled hosts (including
//! `codeberg.org`) and Azure DevOps hosts (`dev.azure.com`,
//! `ssh.dev.azure.com`, legacy `visualstudio.com`) onto their own
//! providers — and the M14 `[forge]` configuration section overrides the
//! autodetection per host, so a host named like one vendor but running
//! the other API resolves correctly.

use crate::forge::Forge;
use crate::forge_azure::AzureDevOpsForge;
use crate::forge_bitbucket::BitbucketForge;
use crate::forge_gitea::GiteaForge;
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
    /// The Gitea/Forgejo API v1 vocabulary (gitea/forgejo-labelled hosts,
    /// codeberg.org; M79).
    Gitea,
    /// The Bitbucket Cloud REST 2.0 vocabulary (bitbucket.org; M79).
    Bitbucket,
    /// The Azure DevOps REST 7.1 vocabulary (dev.azure.com, ssh hosts and
    /// legacy visualstudio.com; M79).
    AzureDevOps,
}

impl ForgeProviderKind {
    /// The registry vocabulary name the capability presets and the
    /// `[forge]` config section key on.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
            Self::Gitea => "gitea",
            Self::Bitbucket => "bitbucket",
            Self::AzureDevOps => "azure-devops",
        }
    }

    /// The provider's declared capability set (M79 T1: reporting, never a
    /// guess — INV-15).
    #[must_use]
    pub fn capabilities(self) -> crate::forge_capabilities::ForgeCapabilities {
        crate::forge_capabilities::capabilities_by_name(self.as_str()).unwrap_or_default()
    }

    /// The payload shape the dashboard attaches per workspace (M79 A1:
    /// "consumed by the UI" — the front-ends read the provider name and
    /// its declared verbs and degrade gracefully, T3).
    #[must_use]
    pub fn capability_payload(self) -> braid_model::ForgeCapabilitiesPayload {
        let caps = self.capabilities();
        braid_model::ForgeCapabilitiesPayload {
            provider: self.as_str().to_string(),
            capabilities: caps.vocabulary().into_iter().map(String::from).collect(),
        }
    }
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
                "gitea" | "forgejo" => ForgeProviderKind::Gitea,
                "bitbucket" => ForgeProviderKind::Bitbucket,
                "azure" | "azure-devops" | "azuredevops" => ForgeProviderKind::AzureDevOps,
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
/// host whose name labels it a GitLab instance resolve to GitLab; since
/// M79 the Bitbucket, Gitea/Forgejo and Azure DevOps hosts resolve to
/// their own providers; every other host keeps the GitHub vocabulary; a
/// per-host override wins.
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
    } else if host == "bitbucket.org"
        || host
            .split('.')
            .any(|label| label.eq_ignore_ascii_case("bitbucket"))
    {
        ForgeProviderKind::Bitbucket
    } else if host == "codeberg.org"
        || host.split('.').any(|label| {
            label.eq_ignore_ascii_case("gitea") || label.eq_ignore_ascii_case("forgejo")
        })
    {
        ForgeProviderKind::Gitea
    } else if host == "dev.azure.com"
        || host == "ssh.dev.azure.com"
        || host.ends_with(".visualstudio.com")
    {
        ForgeProviderKind::AzureDevOps
    } else {
        ForgeProviderKind::GitHub
    }
}

/// The API root for `host` (M78 T1 custom base URLs): an override's base
/// wins, then the per-vendor default — `api.github.com` for github.com,
/// `/api/v3` for GHES hosts (M73 T2), `/api/v4` for GitLab, `/api/v1` for
/// Gitea (M79), Bitbucket Cloud's `2.0` root and the Azure DevOps
/// collection root (`dev.azure.com`; the `org/project` scope rides the
/// parsed remote).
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
        ForgeProviderKind::Gitea => format!("https://{host}/api/v1"),
        ForgeProviderKind::Bitbucket => "https://api.bitbucket.org/2.0".to_string(),
        ForgeProviderKind::AzureDevOps => "https://dev.azure.com".to_string(),
    }
}

/// Builds the provider one parsed remote answers with (T3 wire-up): the
/// autodetection plus per-host overrides decide the kind, and each provider
/// resolves its own credential chain (GitHub: M73 T4/M74; GitLab:
/// `GITLAB_TOKEN`/vault account; Bitbucket: `BITBUCKET_TOKEN`; Gitea:
/// `GITEA_TOKEN`; Azure DevOps: `AZURE_DEVOPS_TOKEN`). The provider is
/// scoped by the parsed ref — Azure DevOps needs the `org/project` pair
/// the four-segment remote carries (M79). One instance per call — the
/// worker's provider cache (INV-13) stays the reuse layer.
#[must_use]
pub fn forge_for_remote(
    parsed: &crate::forge::ForgeRepoRef,
    overrides: &ForgeHostOverrides,
) -> Arc<dyn Forge> {
    let base = api_base_for_host(&parsed.host, overrides);
    match provider_kind_for_host(&parsed.host, overrides) {
        ForgeProviderKind::GitHub => Arc::new(GithubForge::new(&base)),
        ForgeProviderKind::GitLab => Arc::new(GitlabForge::new(&base)),
        ForgeProviderKind::Gitea => Arc::new(GiteaForge::new(&base)),
        ForgeProviderKind::Bitbucket => Arc::new(BitbucketForge::new(&base)),
        ForgeProviderKind::AzureDevOps => Arc::new(AzureDevOpsForge::with_config(
            &base,
            &crate::forge_github::ForgeConfig::default(),
            parsed,
        )),
    }
}

/// Parses a remote URL onto the ref the registry scopes providers with:
/// the generic two-segment shapes first (M73 T3), then the M79 Azure
/// DevOps four-segment shapes; `None` for local paths and non-repository
/// URLs — never guessed (INV-15).
#[must_use]
pub fn parse_remote_for_registry(remote: &str) -> Option<crate::forge::ForgeRepoRef> {
    crate::forge::parse_remote(remote).or_else(|| AzureDevOpsForge::parse_remote(remote))
}

/// Resolves the capability payload one remote's provider declares (M79
/// A1): the payload the daemon attaches per workspace so the UI renders
/// only the actions the forge supports (T3). A non-remote path answers
/// `None` — honest absence (INV-15).
#[must_use]
pub fn capabilities_payload_for_remote(
    remote: &str,
) -> Option<braid_model::ForgeCapabilitiesPayload> {
    let parsed = parse_remote_for_registry(remote)?;
    Some(provider_kind_for_host(&parsed.host, &ForgeHostOverrides::default()).capability_payload())
}
