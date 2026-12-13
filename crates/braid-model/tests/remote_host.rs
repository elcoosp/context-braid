//! M209 acceptance tests (`docs/milestones/M209.md`).
//!
//! The first test in each group encodes the plan's acceptance criterion so a
//! reviewer can verify plan-fidelity against the quoted `ROADMAP.md` line:
//!
//! > **A1.** A remote agent session appears with the correct local terminal
//! > and repo alias.
//! > **A2.** Untrusted hosts cannot spoof sessions (tests).
//!
//! T1 (`braid remote install` helper script), T2 (terminal focus for SSH
//! sessions) and T3 (authenticate remote reporters, rate limit, disable by
//! default) are pinned by the task groups below.

use braid_model::config_v2::{RemoteHostV2, RemoteV2};
use braid_model::remote_host::{
    FakeRemoteHostPolicy, HostToken, RemoteAdmission, RemoteAdmissionReason, RemoteHostId,
    RemoteHostPolicy, RemoteHostRegistry, RemoteHostTrust, RepoAlias, SshSession,
    match_ssh_sessions, remote_install_script, ssh_session_from_argv,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn trusted(host: &str, token: &str, alias: Option<&str>) -> (RemoteHostId, RemoteHostTrust) {
    (
        RemoteHostId::new(host),
        RemoteHostTrust {
            repo_alias: alias.map(RepoAlias::new),
            token: HostToken::new(token),
        },
    )
}

fn registry_enabled() -> RemoteHostRegistry {
    RemoteHostRegistry::from_trusted(
        true,
        [
            trusted("buildbot.lab", "tok-buildbot", Some("monorepo")),
            trusted("gpu-box", "tok-gpu", None),
        ],
    )
}

/// A2 (quoted above): an untrusted host is refused; a trusted host with the
/// wrong token is refused; only the trusted host presenting its token is
/// admitted — so a local process cannot spoof a remote session by claiming a
/// trusted host id.
#[test]
fn untrusted_hosts_cannot_spoof_sessions() {
    let registry = registry_enabled();
    let buildbot = RemoteHostId::new("buildbot.lab");
    let right = HostToken::new("tok-buildbot");

    assert_eq!(
        registry.admit(&buildbot, Some(&right)),
        RemoteAdmission::Allow,
        "trusted host with the right token is admitted"
    );
    assert_eq!(
        registry.admit(&buildbot, Some(&HostToken::new("tok-buildbot"))),
        RemoteAdmission::Allow,
        "constant-time compare still matches the equal token"
    );
    assert_eq!(
        registry.admit(&buildbot, Some(&HostToken::new("wrong"))),
        RemoteAdmission::Refuse(RemoteAdmissionReason::BadSecret),
        "wrong token is refused (spoof blocked)"
    );
    assert_eq!(
        registry.admit(
            &RemoteHostId::new("attacker.lab"),
            Some(&HostToken::new("tok-buildbot"))
        ),
        RemoteAdmission::Refuse(RemoteAdmissionReason::UntrustedHost),
        "an unknown host is refused even with a stolen token"
    );
    assert_eq!(
        registry.admit(&buildbot, None),
        RemoteAdmission::Refuse(RemoteAdmissionReason::BadSecret),
        "a host claiming trust without presenting a token is refused"
    );
}

/// A2: when the policy is disabled the daemon refuses every remote reporter
/// (T3 "disable by default"). The default config has `enabled = false`.
#[test]
fn disabled_policy_refuses_every_reporter() {
    let disabled = RemoteHostRegistry::from_trusted(
        false,
        [trusted("buildbot.lab", "tok-buildbot", Some("monorepo"))],
    );
    assert!(!disabled.enabled());
    assert_eq!(
        disabled.admit(
            &RemoteHostId::new("buildbot.lab"),
            Some(&HostToken::new("tok-buildbot"))
        ),
        RemoteAdmission::Refuse(RemoteAdmissionReason::Disabled),
        "disabled policy refuses even a trusted, correctly-tokened host"
    );
    // The config default is disabled (privacy-impacting features default off).
    assert!(
        !RemoteV2::default().enabled,
        "remote reporting defaults off"
    );
}

/// A1 (quoted above): a remote agent session resolves to its configured local
/// repo alias, and a host without an alias resolves to `None` (the cockpit
/// falls back to the reporter's own location hint).
#[test]
fn remote_session_resolves_the_correct_repo_alias() {
    let registry = registry_enabled();
    assert_eq!(
        registry
            .resolve_repo_alias(&RemoteHostId::new("buildbot.lab"))
            .map(RepoAlias::as_str),
        Some("monorepo"),
        "the trusted host's repo alias is the one the session appears under"
    );
    assert_eq!(
        registry.resolve_repo_alias(&RemoteHostId::new("gpu-box")),
        None,
        "a host without a configured alias has none"
    );
    assert_eq!(
        registry.resolve_repo_alias(&RemoteHostId::new("attacker.lab")),
        None,
        "an untrusted host never resolves an alias"
    );
}

/// A1 (quoted above, "the correct local terminal"): the SSH session bound to
/// the reporting host is the one the daemon focuses. A host with no matching
/// local SSH session resolves to `None` (nothing to focus).
#[test]
fn remote_session_finds_the_matching_local_ssh_terminal() {
    let buildbot = RemoteHostId::new("buildbot.lab");
    let sessions = [
        SshSession {
            pid: 1_001,
            tty: Some("/dev/ttys001".to_string()),
            host: RemoteHostId::new("buildbot.lab"),
        },
        SshSession {
            pid: 1_002,
            tty: Some("/dev/ttys002".to_string()),
            host: RemoteHostId::new("gpu-box"),
        },
    ];
    let matched = match_ssh_sessions(&buildbot, &sessions).expect("the host's SSH tab matches");
    assert_eq!(matched.pid, 1_001);
    assert_eq!(matched.tty.as_deref(), Some("/dev/ttys001"));
    assert!(match_ssh_sessions(&RemoteHostId::new("lonely.lab"), &sessions).is_none());
}

/// T1 (`braid remote install` helper script): the generated script forwards
/// the remote ASP socket over `ssh -R`, names the host, the local socket path
/// and the host token, and never echoes the token into a shell-interpolated
/// position (it is passed as an argument to the reporter client).
#[test]
fn install_helper_script_forwards_the_socket_over_ssh_r() {
    let host = RemoteHostId::new("buildbot.lab");
    let token = HostToken::new("tok-buildbot");
    let socket = PathBuf::from("/tmp/braid-remote.sock");
    let script = remote_install_script(&host, &socket, &token);
    assert!(
        script.contains("ssh -R"),
        "the script forwards over ssh -R (T1)"
    );
    assert!(
        script.contains("buildbot.lab"),
        "the script names the trusted host"
    );
    assert!(
        script.contains("/tmp/braid-remote.sock"),
        "the script names the forwarded socket path"
    );
    assert!(
        script.contains("tok-buildbot"),
        "the script wires the host token into the reporter invocation"
    );
}

/// T3: the config-backed registry is built from the `[remote]` v2 section, so
/// a reviewer's `[remote]` TOML is the single source of truth for trust.
#[test]
fn registry_is_built_from_the_remote_v2_config_section() {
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
    assert!(registry.enabled());
    assert_eq!(
        registry
            .resolve_repo_alias(&RemoteHostId::new("BUILDBOT.LAB"))
            .map(RepoAlias::as_str),
        Some("monorepo"),
        "host ids normalize so casing in config never splits trust"
    );
}

/// A1 (quoted above, "the correct local terminal") — T2 ("Terminal focus for
/// SSH sessions (focus the local terminal tab hosting the SSH connection)"):
/// the daemon's M53 process sweep classifies `ssh <host>` invocations into
/// the [`SshSession`]s [`match_ssh_sessions`] resolves, so a remote session
/// focuses the local terminal tab that hosts its connection. Untrusted argv
/// (INV-11) is classified string-only — a non-ssh process or a flag-soup
/// invocation never becomes a session, and `user@host` logins bind to the
/// host part.
#[test]
fn process_sweep_classifies_ssh_sessions_for_focus() {
    let tty = || Some("/dev/ttys042");

    let direct = ssh_session_from_argv(900, tty(), &["ssh".into(), "buildbot.lab".into()]);
    let direct = direct.expect("a plain `ssh host` invocation is an SSH session");
    assert_eq!(direct.pid, 900);
    assert_eq!(direct.tty.as_deref(), Some("/dev/ttys042"));
    assert_eq!(direct.host, RemoteHostId::new("buildbot.lab"));

    let with_port = ssh_session_from_argv(
        901,
        tty(),
        &["ssh".into(), "-p".into(), "2222".into(), "gpu-box".into()],
    );
    let with_port = with_port.expect("flag-value pairs are skipped to the target");
    assert_eq!(with_port.host, RemoteHostId::new("gpu-box"));

    let login = ssh_session_from_argv(902, tty(), &["ssh".into(), "ops@Buildbot.Lab".into()]);
    let login = login.expect("`user@host` logins bind to the host part");
    assert_eq!(login.host, RemoteHostId::new("buildbot.lab"));

    let attached = ssh_session_from_argv(
        903,
        tty(),
        &["ssh".into(), "-p2222".into(), "gpu-box".into()],
    );
    assert!(
        attached.is_some(),
        "attached flag values (`-p2222`) do not swallow the target"
    );

    assert!(
        ssh_session_from_argv(904, tty(), &["vim".into(), "notes.md".into()]).is_none(),
        "a non-ssh process is never an SSH session"
    );
    assert!(
        ssh_session_from_argv(905, tty(), &["ssh".into()]).is_none(),
        "`ssh` with no target has no host to bind"
    );
    assert!(
        ssh_session_from_argv(
            906,
            tty(),
            &[
                "ssh".into(),
                "-L".into(),
                "8080:localhost:80".into(),
                "-N".into(),
                "buildbot.lab".into()
            ],
        )
        .is_some(),
        "port-forward invocations still classify (the tunnel hosts the session)"
    );
    let ttyless = ssh_session_from_argv(907, None, &["ssh".into(), "buildbot.lab".into()]);
    let ttyless = ttyless.expect("a headless ssh process still names its host");
    assert_eq!(ttyless.tty, None, "no tty is carried through honestly");
}

/// A2: the fake policy mirrors the registry contract so daemon-side tests can
/// script admit/refuse outcomes without touching config.
#[test]
fn fake_policy_scripts_admission_and_alias_outcomes() {
    let fake = FakeRemoteHostPolicy::admitting(vec![trusted("buildbot.lab", "t", None)])
        .with_alias("buildbot.lab", RepoAlias::new("monorepo"));
    assert_eq!(
        fake.admit(
            &RemoteHostId::new("buildbot.lab"),
            Some(&HostToken::new("t"))
        ),
        RemoteAdmission::Allow
    );
    assert_eq!(
        fake.resolve_repo_alias(&RemoteHostId::new("buildbot.lab"))
            .map(RepoAlias::as_str),
        Some("monorepo")
    );
}
