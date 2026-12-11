//! Remote host trust demo (M209, `docs/milestones/M209.md`): builds the
//! trust registry from a `[remote]` config section, admits a reporter,
//! resolves its repo alias, finds the matching local SSH terminal and prints
//! the `braid remote install` helper script.
//!
//! Run with: cargo run -p braid-model --example `remote_hosts_demo`.

use braid_model::config_v2::{RemoteHostV2, RemoteV2};
use braid_model::remote_host::{
    HostToken, RemoteHostId, RemoteHostPolicy, RemoteHostRegistry, RepoAlias, SshSession,
    match_ssh_sessions, remote_install_script,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    // A reviewer-shaped `[remote]` section: one trusted host bound to a repo.
    let mut trusted_hosts = BTreeMap::new();
    trusted_hosts.insert(
        "buildbot.lab".to_string(),
        RemoteHostV2 {
            repo_alias: Some("monorepo".to_string()),
            token: "tok-buildbot".to_string(),
        },
    );
    let remote = RemoteV2 {
        enabled: true,
        trusted_hosts,
    };
    let registry = RemoteHostRegistry::from_config(&remote);

    let buildbot = RemoteHostId::new("buildbot.lab");
    let token = HostToken::new("tok-buildbot");

    println!(
        "remote reporting enabled: {} (M209 T3 default is false)",
        registry.enabled()
    );
    println!(
        "admit buildbot.lab with the right token: {:?}",
        registry.admit(&buildbot, Some(&token))
    );
    println!(
        "admit buildbot.lab with a stolen token: {:?}",
        registry.admit(&buildbot, Some(&HostToken::new("stolen")))
    );
    println!(
        "admit an unknown host: {:?}",
        registry.admit(&RemoteHostId::new("attacker.lab"), Some(&token))
    );
    println!(
        "buildbot.lab repo alias: {:?}",
        registry
            .resolve_repo_alias(&buildbot)
            .map(RepoAlias::as_str)
    );

    // M209 T2: the local SSH session the daemon focuses when buildbot reports.
    let sessions = [SshSession {
        pid: 1_001,
        tty: Some("/dev/ttys001".to_string()),
        host: RemoteHostId::new("buildbot.lab"),
    }];
    if let Some(session) = match_ssh_sessions(&buildbot, &sessions) {
        println!(
            "matched local SSH terminal: pid={} tty={:?}",
            session.pid, session.tty
        );
    }

    // M209 T1: the `braid remote install` helper script.
    let script = remote_install_script(&buildbot, &PathBuf::from("/tmp/braid-remote.sock"), &token);
    println!("--- braid remote install (buildbot.lab) ---");
    print!("{script}");
}
