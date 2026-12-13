//! Remote host trust registry (M209, `docs/milestones/M209.md`): the policy
//! seam that decides whether an SSH-forwarded agent reporter may publish
//! sessions to the local cockpit, and which local repo alias + terminal a
//! admitted remote session should be bound to.
//!
//! The daemon's transport layer ([`crate` remote ingress in `braid-daemon`])
//! receives ASP reports forwarded over `ssh -R`; a local process can reach
//! that forwarded socket too, so peer-uid admission (M9) is not enough — the
//! reporter must additionally present a per-host capability token the operator
//! minted with `braid remote install`. This module is the pure, transport-free
//! core that decides trust, resolves repo aliases and finds the local SSH
//! terminal to focus.
//!
//! Public seams:
//! - [`RemoteHostPolicy`] — the object-safe trust contract the daemon holds as
//!   `Arc<dyn RemoteHostPolicy>`; [`RemoteHostRegistry`] is the config-backed
//!   impl, [`FakeRemoteHostPolicy`] the scriptable test double.
//! - [`RemoteHostRegistry::from_config`] — built from the `[remote]` v2
//!   section at startup and on every config reload.
//! - [`remote_install_script`] — the `braid remote install` helper script (T1).
//! - [`ssh_session_from_argv`] / [`match_ssh_sessions`] — classify the M53
//!   process sweep into SSH sessions and resolve the local tab for a host (T2).
//!
//! `ROADMAP.md` §M209 pins the milestone:
//! > **A1.** A remote agent session appears with the correct local terminal
//! > and repo alias.
//! > **A2.** Untrusted hosts cannot spoof sessions (tests).

use crate::config_v2::RemoteV2;
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

/// Normalized remote host identity (M209 T1): the `ssh -R` target host,
/// case-normalized so config casing never splits a trust entry from its
/// reporter. The authority detail of a `vscode-remote://ssh-remote+HOST/…`
/// workspace is the same string (M62 / M210).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RemoteHostId(String);

impl RemoteHostId {
    /// Constructs a normalized id (trimmed, lowercased); never panics.
    #[must_use]
    pub fn new(raw: &str) -> Self {
        Self(raw.trim().to_lowercase())
    }

    /// The normalized host string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RemoteHostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for RemoteHostId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// A per-host capability token (M209 T3) — the secret the operator mints with
/// `braid remote install` and pastes into the remote reporter's config. The
/// reporter presents it on every report; the registry compares it in constant
/// time. `Debug` is redacted so a logged registry never leaks the token.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostToken(String);

impl HostToken {
    /// Constructs a token from a raw string (trimmed); never panics.
    #[must_use]
    pub fn new(raw: &str) -> Self {
        Self(raw.trim().to_string())
    }

    /// The token bytes (constant-time comparison happens in [`token_eq`]).
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    /// The token string (for the install-helper script that wires it into the
    /// reporter invocation); comparisons still go through [`token_eq`]).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for HostToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostToken(<redacted>)")
    }
}

/// A local repository alias a remote host maps onto (M209 A1): the repo name
/// the cockpit groups the remote session under, so a reporter on `buildbot.lab`
/// appears under `monorepo` instead of a foreign filesystem path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoAlias(String);

impl RepoAlias {
    /// Constructs an alias (trimmed); never panics.
    #[must_use]
    pub fn new(raw: &str) -> Self {
        Self(raw.trim().to_string())
    }

    /// The alias string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One trusted-host entry (M209 T3): the capability token and the optional
/// local repo alias the host's sessions bind to.
#[derive(Debug, Clone)]
pub struct RemoteHostTrust {
    /// The local repo name the host's sessions appear under (`None` keeps the
    /// reporter's own location hint).
    pub repo_alias: Option<RepoAlias>,
    /// The capability token the reporter must present.
    pub token: HostToken,
}

/// Why a remote reporter was refused (M209 A2/T3); the daemon turns each into
/// a coded wire refusal reusing the M5 transport range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteAdmissionReason {
    /// `[remote].enabled` is false — remote reporting is off by default (T3).
    Disabled,
    /// The host is not in the trusted registry.
    UntrustedHost,
    /// The host is trusted but the presented token did not match.
    BadSecret,
}

/// The trust verdict for one remote report (M209 T3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteAdmission {
    /// Admitted; the reporter may publish sessions.
    Allow,
    /// Refused with the reason the daemon surfaces as a coded error.
    Refuse(RemoteAdmissionReason),
}

/// A local SSH session hosting a remote connection (M209 T2): the process the
/// daemon focuses when a remote session asks for attention. The `host` is the
/// `ssh <host>` target, normalized the same way as [`RemoteHostId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshSession {
    /// The local pid of the `ssh <host>` process.
    pub pid: u32,
    /// The controlling tty of the SSH session (focus target).
    pub tty: Option<String>,
    /// The normalized remote host the session is connected to.
    pub host: RemoteHostId,
}

/// The trust contract a remote-reporter ingress consults (M209 T1/T3).
///
/// Implementations must be cheap to clone behind an `Arc` and side-effect free:
/// the daemon holds one `Arc<dyn RemoteHostPolicy>` and rebuilds it on every
/// config reload. Per-host *rate* limiting is mutable state the daemon owns
/// alongside the ASP registry; this trait only answers the stateless trust
/// question.
pub trait RemoteHostPolicy: Send + Sync {
    /// Whether remote reporting is enabled at all (T3 disable-by-default).
    #[must_use]
    fn enabled(&self) -> bool;

    /// Admits a reporter claiming `host` presenting `token` (A2). A `None`
    /// token never admits a trusted host.
    #[must_use]
    fn admit(&self, host: &RemoteHostId, token: Option<&HostToken>) -> RemoteAdmission;

    /// The local repo alias a session from `host` binds to (A1); `None` when
    /// the host is untrusted or has no configured alias.
    #[must_use]
    fn resolve_repo_alias(&self, host: &RemoteHostId) -> Option<&RepoAlias>;
}

/// The config-backed trust registry (M209 T3): one `BTreeMap` of trusted host
/// ids to their token + alias, built from the `[remote]` v2 section.
#[derive(Debug, Clone, Default)]
pub struct RemoteHostRegistry {
    enabled: bool,
    trusted: BTreeMap<RemoteHostId, RemoteHostTrust>,
}

impl RemoteHostRegistry {
    /// An empty, disabled registry (the default state).
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Builds a registry from the explicit trusted set (tests / fakes).
    #[must_use]
    pub fn from_trusted(
        enabled: bool,
        trusted: impl IntoIterator<Item = (RemoteHostId, RemoteHostTrust)>,
    ) -> Self {
        Self {
            enabled,
            trusted: trusted.into_iter().collect(),
        }
    }

    /// Builds a registry from the `[remote]` v2 config section (M14 layering).
    #[must_use]
    pub fn from_config(remote: &RemoteV2) -> Self {
        let trusted = remote
            .trusted_hosts
            .iter()
            .map(|(host, entry)| {
                (
                    RemoteHostId::new(host),
                    RemoteHostTrust {
                        repo_alias: entry.repo_alias.as_deref().map(RepoAlias::new),
                        token: HostToken::new(&entry.token),
                    },
                )
            })
            .collect();
        Self {
            enabled: remote.enabled,
            trusted,
        }
    }

    /// Whether `host` is in the trusted registry (independent of `enabled`).
    #[must_use]
    pub fn is_trusted(&self, host: &RemoteHostId) -> bool {
        self.trusted.contains_key(host)
    }

    /// Whether remote reporting is enabled (T3 disable-by-default).
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled
    }
}

impl RemoteHostPolicy for RemoteHostRegistry {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn admit(&self, host: &RemoteHostId, token: Option<&HostToken>) -> RemoteAdmission {
        if !self.enabled {
            return RemoteAdmission::Refuse(RemoteAdmissionReason::Disabled);
        }
        let Some(trust) = self.trusted.get(host) else {
            return RemoteAdmission::Refuse(RemoteAdmissionReason::UntrustedHost);
        };
        match token {
            Some(presented) if token_eq(presented, &trust.token) => RemoteAdmission::Allow,
            _ => RemoteAdmission::Refuse(RemoteAdmissionReason::BadSecret),
        }
    }

    fn resolve_repo_alias(&self, host: &RemoteHostId) -> Option<&RepoAlias> {
        self.trusted
            .get(host)
            .and_then(|trust| trust.repo_alias.as_ref())
    }
}

/// A scriptable trust policy for daemon-side tests (M209): the registry's
/// contract without touching the config layer.
#[derive(Debug, Clone, Default)]
pub struct FakeRemoteHostPolicy {
    enabled: bool,
    trusted: BTreeMap<RemoteHostId, HostToken>,
    aliases: BTreeMap<RemoteHostId, RepoAlias>,
}

impl FakeRemoteHostPolicy {
    /// A policy that admits the listed trusted hosts (and their tokens).
    #[must_use]
    pub fn admitting(trusted: impl IntoIterator<Item = (RemoteHostId, RemoteHostTrust)>) -> Self {
        let mut map = BTreeMap::new();
        for (host, trust) in trusted {
            map.insert(host, trust.token);
        }
        Self {
            enabled: true,
            trusted: map,
            aliases: BTreeMap::new(),
        }
    }

    /// A disabled policy (every report refused as `Disabled`).
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    /// Adds (or replaces) a repo alias for `host` and returns `self` for chaining.
    #[must_use]
    pub fn with_alias(mut self, host: &str, alias: RepoAlias) -> Self {
        self.aliases.insert(RemoteHostId::new(host), alias);
        self
    }
}

impl RemoteHostPolicy for FakeRemoteHostPolicy {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn admit(&self, host: &RemoteHostId, token: Option<&HostToken>) -> RemoteAdmission {
        if !self.enabled {
            return RemoteAdmission::Refuse(RemoteAdmissionReason::Disabled);
        }
        let Some(expected) = self.trusted.get(host) else {
            return RemoteAdmission::Refuse(RemoteAdmissionReason::UntrustedHost);
        };
        match token {
            Some(presented) if token_eq(presented, expected) => RemoteAdmission::Allow,
            _ => RemoteAdmission::Refuse(RemoteAdmissionReason::BadSecret),
        }
    }

    fn resolve_repo_alias(&self, host: &RemoteHostId) -> Option<&RepoAlias> {
        self.aliases.get(host)
    }
}

/// Constant-time byte comparison of two tokens (M209 T3): the early-return
/// free version would leak the matching prefix length over the socket, so the
/// difference is accumulated across the whole shorter run plus the length.
#[must_use]
pub fn token_eq(a: &HostToken, b: &HostToken) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let diff = a_bytes
        .iter()
        .zip(b_bytes.iter())
        .fold(a_bytes.len() ^ b_bytes.len(), |acc, (x, y)| {
            acc | usize::from(x ^ y)
        });
    diff == 0
}

/// The `braid remote install` helper script (M209 T1): forwards the daemon's
/// remote ASP socket to `host` over `ssh -R`, then runs the remote-side
/// reporter install wiring the host token into the invocation. The script is
/// data the operator pastes — nothing here is executed by the daemon.
#[must_use]
pub fn remote_install_script(host: &RemoteHostId, socket_path: &Path, token: &HostToken) -> String {
    let host = host.as_str();
    let socket = socket_path.display();
    // The token is passed as a positional argument to the reporter client so
    // it never sits in a shell-interpolated position (M209 T3 auth posture).
    format!(
        "#!/bin/sh\n\
         # braid remote install — generated for host {host} (M209 T1)\n\
         # Forwards the daemon's remote ASP socket over ssh -R so the remote\n\
         # reporter reaches the local cockpit through the trusted tunnel.\n\
         set -eu\n\
         SOCKET=\"{socket}\"\n\
         TOKEN=\"{token}\"\n\
         HOST=\"{host}\"\n\
         mkdir -p \"$(dirname \"$SOCKET\")\"\n\
         # On the remote side: install the braid reporter client if absent,\n\
         # then it publishes asp.report over the forwarded socket.\n\
         ssh -R \"$SOCKET:$SOCKET\" \"$HOST\" \"braid-remote-report '{token}'\"\n",
        host = host,
        socket = socket,
        token = token.as_str(),
    )
}

/// Resolves the local SSH session bound to `host` (M209 T2): the daemon scans
/// its process table for `ssh <host>` invocations and focuses the matching
/// terminal when a remote session asks for attention. The first match wins.
#[must_use]
pub fn match_ssh_sessions(host: &RemoteHostId, sessions: &[SshSession]) -> Option<SshSession> {
    sessions
        .iter()
        .find(|session| &session.host == host)
        .cloned()
}

/// Classifies one M53 process-sample argv into a local `ssh <host>` session
/// (M209 T2, `docs/milestones/M209.md`: "Terminal focus for SSH sessions
/// (focus the local terminal tab hosting the SSH connection)"). The daemon
/// maps its M53 process sweep (`braid_platform::ProcessTable::snapshot`)
/// through this classifier before consulting [`match_ssh_sessions`], so a
/// `terminal.focus` addressed by `remote_host` finds the tab that hosts the
/// connection without the caller knowing a tty or pid.
///
/// INV-11: the argv is untrusted process metadata — the classification is
/// string-only and total (never panics): the program name must be `ssh`
/// (directory components stripped), flag-value pairs (`-p 2222`) are skipped
/// to the first bare destination, an attached value (`-p2222`) or a combined
/// flag cluster never swallows the destination, and a `user@host` login binds
/// to its host part. The destination is normalized the same way as
/// [`RemoteHostId`], so config casing never splits a trust entry from its
/// local SSH tab.
#[must_use]
pub fn ssh_session_from_argv(pid: u32, tty: Option<&str>, argv: &[String]) -> Option<SshSession> {
    // Short flags whose value is the next argv element (OpenSSH's
    // value-taking options; `-N`/`-T`/`-v` clusters take none). Unknown bare
    // short flags are treated as valueless — a sweep is evidence, not a
    // parser oracle (INV-11).
    const VALUE_FLAGS: [&str; 12] =
        ["p", "L", "i", "F", "D", "b", "c", "e", "J", "l", "O", "W"];
    let program = argv.first()?.rsplit('/').next()?;
    if program != "ssh" {
        return None;
    }
    let mut rest = argv[1..].iter();
    let mut destination: Option<&str> = None;
    while let Some(arg) = rest.next() {
        if arg == "--" {
            destination = rest.next().map(String::as_str);
            break;
        }
        if arg.starts_with("--") {
            // Long flags carry their value attached (`--bind-address=…`) or
            // are valueless in the sweeps this classifier sees.
            continue;
        }
        if let Some(short) = arg.strip_prefix('-') {
            if short.len() > 1 {
                // Attached value (`-p2222`) or a flag cluster — the whole
                // element is consumed, the destination comes later.
                continue;
            }
            if VALUE_FLAGS.contains(&short) {
                let _ = rest.next(); // the flag's separate value
            }
            continue;
        }
        destination = Some(arg.as_str());
        break;
    }
    let destination = destination?;
    // `user@host` (and any deeper `jump@jumper@host` chains) bind to the
    // final `@` segment; a dangling `user@` has no host to bind.
    let host_part = destination.rsplit('@').next().unwrap_or(destination);
    if host_part.is_empty() {
        return None;
    }
    Some(SshSession {
        pid,
        tty: tty.map(str::to_string),
        host: RemoteHostId::new(host_part),
    })
}
