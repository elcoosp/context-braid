//! M135 migration tests — `drop.json` v0.2 → v2 transport settings
//! (`docs/milestones/M135.md` T4).
//!
//! Plan lines pinned:
//!
//! > **T4.** Migrate v0.2 `drop.json` automatically.
//!
//! > **A3.** Existing users' drops keep working after upgrade.
//!
//! The v0.2 document is `{repo, release_id, token?}` (M74 migrated the
//! token into the vault; the file itself never grew a transport key). The
//! v2 reader maps the legacy shape onto the GitHub release transport —
//! the audited behaviour — and parses the new explicit `transport` key
//! for the added implementations. Nothing is invented: an unknown or
//! malformed document reads as *unconfigured* (INV-15: honest state), the
//! same as the pre-M135 loader.

use braid_daemon::drop_inbox::DropConfigFile;
use braid_daemon::drop_transport::{DropSettings, parse_drop_settings};

/// A3/T4 — every documented legacy shape maps to the GitHub release
/// transport with identical coordinates.
#[test]
fn legacy_documents_map_to_the_github_release_transport() {
    for raw in [
        r#"{"repo": "acme/drops", "release_id": 7}"#,
        r#"{"repo": "acme/drops", "release_id": 7, "token": "ghp_legacy"}"#,
    ] {
        let settings = parse_drop_settings(raw);
        assert_eq!(
            settings,
            Some(DropSettings::GitHubRelease {
                repo: "acme/drops".into(),
                release_id: 7,
            }),
            "A3: {raw} keeps working as the audited transport"
        );
    }
}

/// T4 — the explicit v2 shapes parse; the transport key wins over the
/// implicit legacy default.
#[test]
fn v2_documents_parse_all_transports() {
    let github_release = parse_drop_settings(
        r#"{"transport": "github_release", "repo": "acme/drops", "release_id": 9}"#,
    );
    assert_eq!(
        github_release,
        Some(DropSettings::GitHubRelease {
            repo: "acme/drops".into(),
            release_id: 9,
        })
    );

    let github_repo = parse_drop_settings(
        r#"{"transport": "github_repo", "repo": "acme/widgets", "branch": "agent-drops", "dir": "drops"}"#,
    );
    assert_eq!(
        github_repo,
        Some(DropSettings::GitHubRepo {
            repo: "acme/widgets".into(),
            branch: "agent-drops".into(),
            dir: "drops".into(),
        })
    );

    let folder = parse_drop_settings(
        r#"{"transport": "folder", "root": "/Users/dev/Downloads/agent-drops", "delete_consumed": true}"#,
    );
    assert_eq!(
        folder,
        Some(DropSettings::Folder {
            root: "/Users/dev/Downloads/agent-drops".into(),
            delete_consumed: true,
        })
    );

    let s3 = parse_drop_settings(
        r#"{"transport": "s3", "endpoint": "https://s3.example.test", "bucket": "agent-drops", "prefix": "drops/", "access_key_id": "AKID", "secret_access_key": "shh"}"#,
    );
    assert_eq!(
        s3,
        Some(DropSettings::S3 {
            endpoint: "https://s3.example.test".into(),
            bucket: "agent-drops".into(),
            prefix: "drops/".into(),
            access_key_id: "AKID".into(),
            secret_access_key: "shh".into(),
        })
    );
}

/// T4 — malformed and unknown documents read as unconfigured (INV-15),
/// never as a guessed transport.
#[test]
fn malformed_documents_read_as_unconfigured() {
    assert_eq!(parse_drop_settings(""), None, "empty file");
    assert_eq!(parse_drop_settings("not json"), None, "not JSON");
    assert_eq!(
        parse_drop_settings(r#"{"transport": "webdav", "url": "https://x"}"#),
        None,
        "unknown transport is rejected"
    );
    assert_eq!(
        parse_drop_settings(r#"{"transport": "folder"}"#),
        None,
        "a folder transport without a root is unconfigured"
    );
    assert_eq!(
        parse_drop_settings(r#"{"repo": "", "release_id": 7}"#),
        None,
        "an empty repo is the legacy unconfigured shape"
    );
    assert_eq!(
        parse_drop_settings(r#"{"repo": "acme/drops", "release_id": 0}"#),
        None,
        "release_id 0 is the legacy unconfigured shape"
    );
}

/// T4 — the v2 `transport` key rides the existing `DropConfigFile` loader
/// without breaking it (the M74 token migration keeps working on v2
/// documents).
#[test]
fn drop_config_file_tolerates_the_transport_key() {
    let parsed: DropConfigFile = serde_json::from_str(
        r#"{"transport": "github_release", "repo": "acme/drops", "release_id": 7}"#,
    )
    .unwrap_or_else(|_| DropConfigFile::default());
    assert_eq!(parsed.repo, "acme/drops");
    assert_eq!(parsed.release_id, 7);
    assert!(parsed.transport.is_none() || parsed.transport.as_deref() == Some("github_release"));
}
