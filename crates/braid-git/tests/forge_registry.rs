//! M78 T3 (`docs/milestones/M78.md`) — "Provider autodetection from remotes
//! with per-host overrides in config." The registry maps a remote host onto
//! the provider kind (`github.com`/GHES hosts → [`GitHub`], `gitlab.com`
//! and self-managed GitLab hosts → [`GitLab`]), and the `[forge]`
//! configuration section (M14 `ConfigV2`) overrides the autodetection per
//! host.
//!
//! [`GitHub`]: braid_git::forge_registry::ForgeProviderKind::GitHub
//! [`GitLab`]: braid_git::forge_registry::ForgeProviderKind::GitLab

use braid_git::forge_registry::{
    ForgeHostOverride, ForgeHostOverrides, ForgeProviderKind, api_base_for_host,
    provider_kind_for_host,
};
use braid_model::config_v2::{ConfigV2, ForgeHostOverrideV2, ForgeV2};

#[test]
fn autodetection_maps_the_documented_hosts() {
    assert_eq!(
        provider_kind_for_host("github.com", &ForgeHostOverrides::default()),
        ForgeProviderKind::GitHub
    );
    // GHES hosts keep the GitHub vocabulary (M73 T3 carried over).
    assert_eq!(
        provider_kind_for_host("ghe.acme.dev", &ForgeHostOverrides::default()),
        ForgeProviderKind::GitHub
    );
    assert_eq!(
        provider_kind_for_host("gitlab.com", &ForgeHostOverrides::default()),
        ForgeProviderKind::GitLab
    );
    // Self-managed GitLab instances are recognized by their host name.
    assert_eq!(
        provider_kind_for_host("gitlab.acme.dev", &ForgeHostOverrides::default()),
        ForgeProviderKind::GitLab
    );
}

#[test]
fn per_host_overrides_win_over_autodetection() {
    let mut overrides = ForgeHostOverrides::default();
    overrides.per_host.insert(
        "ghe.acme.dev".to_string(),
        ForgeHostOverride {
            provider: ForgeProviderKind::GitLab,
            base: None,
        },
    );
    overrides.per_host.insert(
        "gitlab.internal".to_string(),
        ForgeHostOverride {
            provider: ForgeProviderKind::GitHub,
            base: Some("https://gitlab.internal/api/v3".to_string()),
        },
    );
    assert_eq!(
        provider_kind_for_host("ghe.acme.dev", &overrides),
        ForgeProviderKind::GitLab
    );
    assert_eq!(
        provider_kind_for_host("gitlab.internal", &overrides),
        ForgeProviderKind::GitHub
    );
    // Unlisted hosts still autodetect.
    assert_eq!(
        provider_kind_for_host("github.com", &overrides),
        ForgeProviderKind::GitHub
    );
    assert_eq!(
        api_base_for_host("gitlab.internal", &overrides),
        "https://gitlab.internal/api/v3"
    );
}

#[test]
fn api_bases_follow_the_host_vocabulary() {
    // github.com carries no version suffix; GHES hosts keep `/api/v3`
    // (M73 T2); GitLab is always `/api/v4`.
    assert_eq!(
        api_base_for_host("github.com", &ForgeHostOverrides::default()),
        "https://api.github.com"
    );
    assert_eq!(
        api_base_for_host("ghe.acme.dev", &ForgeHostOverrides::default()),
        "https://ghe.acme.dev/api/v3"
    );
    assert_eq!(
        api_base_for_host("gitlab.com", &ForgeHostOverrides::default()),
        "https://gitlab.com/api/v4"
    );
    assert_eq!(
        api_base_for_host("gitlab.acme.dev", &ForgeHostOverrides::default()),
        "https://gitlab.acme.dev/api/v4"
    );
}

#[test]
fn config_section_drives_the_overrides() {
    // T3: "per-host overrides in config" — the M14 `[forge]` section
    // converts onto the registry map; unknown providers are skipped, never
    // guessed.
    let config = ConfigV2 {
        forge: ForgeV2 {
            offline: false,
            overrides: [
                (
                    "ghe.acme.dev".to_string(),
                    ForgeHostOverrideV2 {
                        provider: "gitlab".to_string(),
                        base: None,
                    },
                ),
                (
                    "legacy.acme.dev".to_string(),
                    ForgeHostOverrideV2 {
                        provider: "sourcehut".to_string(),
                        base: None,
                    },
                ),
            ]
            .into_iter()
            .collect(),
        },
        ..ConfigV2::default()
    };
    let overrides = ForgeHostOverrides::from_config_v2(&config.forge);
    assert_eq!(
        overrides.per_host.get("ghe.acme.dev").map(|o| o.provider),
        Some(ForgeProviderKind::GitLab)
    );
    assert!(
        !overrides.per_host.contains_key("legacy.acme.dev"),
        "unknown provider vocabulary is ignored, never guessed"
    );
}
