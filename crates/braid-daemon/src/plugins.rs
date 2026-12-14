//! The M202 plugin runtime (`docs/milestones/M202.md` T1/T3/T4): the
//! out-of-process, capability-gated plugin host — the daemon-side twin
//! of [`braid_model::plugins`].
//!
//! > **T1.** Plugin runtime: subprocess JSON-RPC ... with manifests
//! > declaring capabilities (events, actions, network hosts, filesystem
//! > scopes); lifecycle, crash isolation, resource limits.
//! > **T3.** Permission prompts, signing/verification, kill switch,
//! > per-plugin logs and metrics.
//! > **T4.** Version negotiation with the local API.
//!
//! ## Where the host sits
//!
//! A plugin is a user-installed process described by a
//! [`PluginManifest`](braid_model::plugins::PluginManifest). The host
//! ([`PluginHost`]) keeps one slot per plugin and gates every request
//! through the same posture as the M180 sandbox: the global kill
//! switch, the per-plugin enable flag, the quarantine budget, the
//! consent ledger (first-run prompt, capability-drift re-prompt —
//! [`PluginFingerprint`](braid_model::plugins::PluginFingerprint)) and
//! finally the per-request capability gate (A2: "Plugins cannot exceed
//! declared capabilities"). Only a fully allowed request reaches the
//! transport.
//!
//! ## Crash isolation and resource limits (T1/A1)
//!
//! The real transport ([`StdioPluginTransport`]) spawns the child
//! argv-direct (never a shell) per exchange, so a crashing plugin can
//! only fail its own exchange — the daemon never shares state with the
//! child (A1: "A faulty plugin cannot crash or stall the daemon").
//! Every read is bounded by the manifest's `rpc_timeout_ms` and
//! `max_output_bytes`; after `restart_budget` consecutive failures the
//! slot is quarantined and denied without another spawn until an
//! explicit [`PluginHost::reset_quarantine`]. Fault injection is
//! covered by `tests/plugins.rs` against real `/bin/sh` children.
//!
//! ## Wire protocol (T4)
//!
//! One exchange is two line-delimited JSON-RPC requests over the
//! child's stdio (the D-03 line-delimited convention): `initialize` —
//! whose reply must advertise the negotiated `protocolVersion`, else
//! the exchange fails closed — then exactly one request (`action.invoke`,
//! `event`, `fetch`, `fs.write`). The deterministic in-repo transport
//! ([`ScriptedTransport`], the M2 fake-platform convention) answers the
//! handshake automatically and replays canned replies, so tests and the
//! demo exercise the full gate chain without a child process.

use crate::metrics;
use braid_model::plugins::{PLUGIN_API_VERSION, PluginError, PluginFingerprint, PluginManifest};
use std::collections::{BTreeMap, VecDeque};
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The request cap (INV-13: bounded input). A request payload past this
/// is denied at the gate — a plugin cannot make the host serialise an
/// unbounded envelope.
const MAX_REQUEST_BYTES: usize = 64 * 1024;

/// Why the gate refused one request before the plugin was contacted
/// (A2). The stable tokens ride the audit/CLI surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginDenyReason {
    /// The operator's global kill switch is closed (T3).
    KillSwitch,
    /// This plugin is individually disabled (T3).
    PluginDisabled,
    /// No recorded consent yet (T3: first-run prompt).
    NeedsConsent,
    /// The manifest's capabilities changed since consent (drift).
    ConsentDrift,
    /// The plugin id is unknown to the host.
    UnknownPlugin,
    /// The manifest failed validation (it is never stored, so this
    /// class also covers internal-consistency refusals).
    ManifestInvalid,
    /// The action is not on the manifest's allow-list (A2).
    ActionNotDeclared,
    /// The event is not on the manifest's allow-list (A2).
    EventNotDeclared,
    /// The network host is not declared exactly (A2; validation
    /// forbids wildcards, so exact match is the only match).
    HostNotDeclared,
    /// The write path is outside every declared directory (A2).
    WriteOutsideDeclaredDirs,
    /// The request payload exceeds [`MAX_REQUEST_BYTES`] (INV-13).
    PayloadLimit,
    /// The plugin failed `restart_budget` exchanges in a row (T1).
    Quarantined,
}

impl PluginDenyReason {
    /// The stable wire token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KillSwitch => "kill_switch",
            Self::PluginDisabled => "plugin_disabled",
            Self::NeedsConsent => "needs_consent",
            Self::ConsentDrift => "consent_drift",
            Self::UnknownPlugin => "unknown_plugin",
            Self::ManifestInvalid => "manifest_invalid",
            Self::ActionNotDeclared => "action_not_declared",
            Self::EventNotDeclared => "event_not_declared",
            Self::HostNotDeclared => "host_not_declared",
            Self::WriteOutsideDeclaredDirs => "write_outside_declared_dirs",
            Self::PayloadLimit => "payload_limit",
            Self::Quarantined => "quarantined",
        }
    }
}

/// Why a *contacted* exchange failed (A1: every class is isolated — the
/// host stays up and the slot budgets the failure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginFailureReason {
    /// The child did not answer within the manifest's RPC budget (T1).
    Timeout,
    /// The child exited non-zero or closed its pipes before replying.
    Crashed {
        /// The child's exit code (when reported by the OS).
        code: i32,
    },
    /// The reply is not usable JSON-RPC or advertises the wrong
    /// protocol version (T4: fail closed).
    Protocol(String),
    /// The reply exceeded the manifest's output cap (T1).
    OutputLimit {
        /// The cap in bytes.
        limit: usize,
    },
    /// The transport itself failed (spawn error, script exhausted).
    Transport(String),
}

impl PluginFailureReason {
    /// The stable wire token (the audit/CLI surface).
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Crashed { .. } => "crashed",
            Self::Protocol(_) => "protocol",
            Self::OutputLimit { .. } => "output_limit",
            Self::Transport(_) => "transport",
        }
    }
}

/// The outcome of one host request. `Ran` carries the bounded reply
/// line verbatim — it is data (INV-11), never parsed into host
/// instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginDecision {
    /// The request passed the gates, the plugin answered within its
    /// limits.
    Ran {
        /// The plugin id.
        plugin: String,
        /// The plugin's reply line (data; bounded by the output cap).
        reply: String,
    },
    /// The gate refused the request before the plugin was contacted.
    Denied {
        /// The plugin id.
        plugin: String,
        /// Why (the stable reason token; see [`PluginDenyReason`]).
        reason: PluginDenyReason,
    },
    /// The plugin was contacted and the exchange failed (A1 class).
    Failed {
        /// The plugin id.
        plugin: String,
        /// Why (see [`PluginFailureReason`]).
        reason: PluginFailureReason,
    },
}

/// The transport seam (T1): one implementation per transport — the
/// stdio client for the real daemon, deterministic scripts for tests
/// and the demo. One `transact` call = one child exchange (spawn,
/// handshake, request, reap).
pub trait PluginTransport: Send + Sync {
    /// Sends every `requests` line to the child and returns the same
    /// number of reply lines, each bounded by the transport's cap.
    ///
    /// # Errors
    ///
    /// [`PluginTransportError`] for every failure class; the host maps
    /// each to a [`PluginDecision::Failed`] and budgets the slot.
    fn transact(&self, requests: &[String]) -> Result<Vec<String>, PluginTransportError>;
}

/// The transport failure taxonomy (the host's [`PluginFailureReason`]
/// plus spawn I/O).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginTransportError {
    /// No reply within the budget.
    Timeout,
    /// The child died before the expected replies arrived.
    ChildCrashed {
        /// The exit code the OS reported.
        code: i32,
    },
    /// The reply line is malformed.
    Protocol(String),
    /// A reply exceeded the cap.
    OutputLimit {
        /// The cap in bytes.
        limit: usize,
    },
    /// Spawn or pipe I/O failed.
    Transport(String),
}

/// The stdio transport (T1): spawns the manifest's entry argv-direct,
/// speaks the two-request line-delimited JSON-RPC exchange over its
/// stdio, bounds every read by the manifest's limits and reaps the
/// child whichever way the exchange goes.
pub struct StdioPluginTransport {
    /// The absolute entry command (validated at registration).
    command: String,
    /// The fixed argument vector.
    args: Vec<String>,
    /// The per-exchange budget in milliseconds (T1).
    timeout_ms: u64,
    /// The per-reply cap in bytes (T1).
    output_cap: usize,
}

impl StdioPluginTransport {
    /// Builds the transport for one manifest entry + limits.
    #[must_use]
    pub fn new(manifest: &PluginManifest) -> Self {
        Self {
            command: manifest.entry.command.clone(),
            args: manifest.entry.args.clone(),
            timeout_ms: manifest.limits.rpc_timeout_ms,
            output_cap: manifest.limits.max_output_bytes,
        }
    }
}

impl PluginTransport for StdioPluginTransport {
    fn transact(&self, requests: &[String]) -> Result<Vec<String>, PluginTransportError> {
        let mut child = std::process::Command::new(&self.command)
            .args(&self.args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|err| PluginTransportError::Transport(format!("spawning: {err}")))?;
        let outcome = self.drive(&mut child, requests);
        // Whichever way the exchange went, the child is reaped: a
        // crashed plugin leaves nothing behind (A1).
        let _ = child.kill(); // M29: the child is ours; a dead child is fine.
        // best-effort reap: the exchange outcome is already decided (M29 rationale).
        let _ = child.wait();
        outcome
    }
}

impl StdioPluginTransport {
    /// The exchange conversation over one child: write every request
    /// line, read the same number of replies with a shared deadline.
    fn drive(
        &self,
        child: &mut std::process::Child,
        requests: &[String],
    ) -> Result<Vec<String>, PluginTransportError> {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| PluginTransportError::Transport("child stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| PluginTransportError::Transport("child stdout unavailable".into()))?;

        // One reader thread feeds every stdout line into a channel; the
        // main thread bounds each wait by the manifest's budget (T1) —
        // a silent child degrades to `Timeout`, never a wedged daemon.
        let (tx, rx) = std::sync::mpsc::channel::<Result<String, PluginTransportError>>();
        let cap = self.output_cap;
        std::thread::spawn(move || {
            use std::io::Read as _;
            let read_cap = u64::try_from(cap.saturating_add(1)).unwrap_or(u64::MAX);
            let mut reader = std::io::BufReader::new(stdout.take(read_cap));
            loop {
                let mut line = String::new();
                match std::io::BufRead::read_line(&mut reader, &mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        if line.len() > cap {
                            // best-effort send: a dropped receiver must not wedge the reader (M29 rationale)
                            let _ = tx.send(Err(PluginTransportError::OutputLimit { limit: cap }));
                            return;
                        }
                        if tx.send(Ok(line)).is_err() {
                            return;
                        }
                    }
                }
            }
        });

        for request in requests {
            writeln!(stdin, "{request}")
                .map_err(|err| PluginTransportError::Transport(format!("writing: {err}")))?;
        }
        stdin
            .flush()
            .map_err(|err| PluginTransportError::Transport(format!("flushing: {err}")))?;

        let deadline = Instant::now() + Duration::from_millis(self.timeout_ms);
        let mut replies = Vec::with_capacity(requests.len());
        for _ in 0..requests.len() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(remaining) {
                // A bounded line arrived (or the reader hit the output
                // cap — `?` propagates `OutputLimit`).
                Ok(line_result) => replies.push(line_result?),
                // The budget expired: a silent child degrades to
                // `Timeout`, never a wedged daemon (T1).
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Err(PluginTransportError::Timeout);
                }
                // The child closed its pipes before the expected
                // replies: report the OS exit code (A1 fault class).
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let code = child
                        .wait()
                        .map_or(-1, |status| status.code().unwrap_or(-1));
                    return Err(PluginTransportError::ChildCrashed { code });
                }
            }
        }
        Ok(replies)
    }
}

/// The deterministic scripted transport (the M2 fake-platform
/// convention, public so tests, benches and the demo share one fake):
/// it answers the `initialize` handshake automatically at the host's
/// protocol version and replays the canned replies in order for every
/// other request. An exhausted script is a transport failure, never a
/// panic.
pub struct ScriptedTransport {
    /// The canned replies still to play.
    replies: Mutex<VecDeque<String>>,
    /// The reply replayed forever once the script is exhausted (the
    /// benches' steady-state Ran path; `None` = exhaustion is a
    /// failure).
    loop_reply: Mutex<Option<String>>,
    /// The handshake reply (overridable for the T4 mismatch tests).
    handshake: String,
    /// Every request line the host sent (shared assertion surface).
    sent: Mutex<Option<Arc<Mutex<Vec<String>>>>>,
}

impl ScriptedTransport {
    /// Builds the transport over the canned request replies.
    #[must_use]
    pub fn new(replies: &[&str]) -> Self {
        Self {
            replies: Mutex::new(replies.iter().map(|s| (*s).to_string()).collect()),
            loop_reply: Mutex::new(None),
            handshake: format!("{{\"result\":{{\"protocolVersion\":{PLUGIN_API_VERSION}}}}}"),
            sent: Mutex::new(None),
        }
    }

    /// Replays `reply` forever once the script is exhausted (the M27
    /// benches' steady-state Ran path; a bench never wants exhaustion).
    #[must_use]
    pub fn looping(reply: &str) -> Self {
        let mut transport = Self::new(&[]);
        transport.loop_reply = Mutex::new(Some(reply.to_string()));
        transport
    }

    /// Overrides the automatic handshake reply (the T4 version-mismatch
    /// rig).
    #[must_use]
    pub fn with_handshake(mut self, line: &str) -> Self {
        self.handshake = line.to_string();
        self
    }

    /// Shares the sent-request log with the test (every request line
    /// the host wrote, in order).
    #[must_use]
    pub fn with_sent_log(mut self, log: Arc<Mutex<Vec<String>>>) -> Self {
        self.sent = Mutex::new(Some(log));
        self
    }

    fn record_sent(&self, line: &str) {
        if let Ok(guard) = self.sent.lock()
            && let Some(log) = guard.as_ref()
            && let Ok(mut entries) = log.lock()
        {
            entries.push(line.to_string());
        }
    }
}

impl PluginTransport for ScriptedTransport {
    fn transact(&self, requests: &[String]) -> Result<Vec<String>, PluginTransportError> {
        let mut replies = Vec::with_capacity(requests.len());
        for request in requests {
            self.record_sent(request);
            let reply = if request.contains("\"initialize\"") {
                self.handshake.clone()
            } else {
                let mut guard = self
                    .replies
                    .lock()
                    .map_err(|_| PluginTransportError::Transport("script poisoned".into()))?;
                match guard.pop_front() {
                    Some(reply) => reply,
                    // The steady-state looping path (the benches); with
                    // no loop reply an exhausted script is a failure.
                    None => self
                        .loop_reply
                        .lock()
                        .map_err(|_| PluginTransportError::Transport("script poisoned".into()))?
                        .clone()
                        .ok_or_else(|| {
                            PluginTransportError::Transport("script exhausted".into())
                        })?,
                }
            };
            replies.push(reply);
        }
        Ok(replies)
    }
}

/// The per-plugin counters snapshot (T3: per-plugin metrics). Monotone
/// counters; the facade (`crate::metrics`) carries the same increments
/// to the daemon's metrics endpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PluginCounters {
    /// Exchanges the host attempted (post-gate).
    pub calls: u64,
    /// Requests the gate denied (pre-transport).
    pub denied: u64,
    /// Exchanges that failed after contact (A1 class).
    pub failures: u64,
}

/// One registration record (T2): the extension point a plugin
/// provides, queryable by the consuming subsystems and the `braid
/// plugin` CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRegistration {
    /// The plugin id.
    pub plugin: String,
    /// The extension point token (see
    /// [`braid_model::plugins::ExtensionPoint::as_str`]).
    pub point: String,
}

/// One slot's status snapshot (T3: the status/health surface).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginStatus {
    /// The plugin id.
    pub id: String,
    /// The display name.
    pub name: String,
    /// The plugin's own version.
    pub version: String,
    /// The negotiated protocol version (T4).
    pub negotiated_api: u32,
    /// The per-plugin enable flag (the global kill switch is separate).
    pub enabled: bool,
    /// `true` when the slot has no consecutive failures and is not
    /// quarantined.
    pub healthy: bool,
    /// The quarantine flag (T1 lifecycle).
    pub quarantined: bool,
    /// Consecutive failed exchanges since the last success.
    pub consecutive_failures: u32,
    /// The declared extension point tokens.
    pub provides: Vec<String>,
}

struct PluginSlot {
    manifest: PluginManifest,
    fingerprint: PluginFingerprint,
    transport: Option<Arc<dyn PluginTransport>>,
    enabled: bool,
    quarantined: bool,
    consecutive_failures: u32,
    negotiated_api: u32,
    counters: PluginCounters,
}

/// The M202 plugin host (T1/T3/T4): registers validated manifests,
/// gates every request (kill switch → per-plugin enable → quarantine →
/// consent → capability → payload cap), drives the transport and
/// budgets failures. Never panics: a poisoned lock fails closed (the
/// request is denied), and every exchange outcome is a
/// [`PluginDecision`].
pub struct PluginHost {
    slots: Mutex<BTreeMap<String, PluginSlot>>,
    /// The recorded consent fingerprints (the M180 ledger semantics).
    consent: Mutex<BTreeMap<String, PluginFingerprint>>,
    /// The global kill switch (T3): `true` = plugins are allowed.
    enabled: AtomicBool,
}

impl PluginHost {
    /// Builds an empty host with the kill switch open.
    #[must_use]
    pub fn new() -> Self {
        Self {
            slots: Mutex::new(BTreeMap::new()),
            consent: Mutex::new(BTreeMap::new()),
            enabled: AtomicBool::new(true),
        }
    }

    /// Validates and registers `manifest` (A2: an invalid manifest is
    /// never stored). Replaces any prior slot for the same id — the new
    /// fingerprint governs, so capability drift re-prompts.
    pub fn register(&self, manifest: PluginManifest) -> Vec<PluginError> {
        let errors = braid_model::plugins::validate(&manifest);
        if !errors.is_empty() {
            return errors;
        }
        let negotiated = braid_model::plugins::negotiate(manifest.api_version);
        let Ok(negotiated_api) = negotiated else {
            return vec![PluginError::ApiUnsupported {
                declared: manifest.api_version,
                min: braid_model::plugins::MIN_SUPPORTED_PLUGIN_API,
                max: braid_model::plugins::MAX_SUPPORTED_PLUGIN_API,
            }];
        };
        let fingerprint = PluginFingerprint::of(&manifest);
        let default_transport: Arc<dyn PluginTransport> =
            Arc::new(StdioPluginTransport::new(&manifest));
        if let Ok(mut slots) = self.slots.lock() {
            // A replacement keeps the installed transport (a manifest
            // reload never rewires the process seam); every other slot
            // state resets with the new manifest — the fingerprint
            // change already forces re-consent.
            let transport = slots
                .get(&manifest.id)
                .and_then(|slot| slot.transport.clone())
                .unwrap_or(default_transport);
            slots.insert(
                manifest.id.clone(),
                PluginSlot {
                    manifest,
                    fingerprint,
                    transport: Some(transport),
                    enabled: true,
                    quarantined: false,
                    consecutive_failures: 0,
                    negotiated_api,
                    counters: PluginCounters::default(),
                },
            );
        }
        Vec::new()
    }

    /// Returns the stored manifest for `id` (the consent/CLI surface).
    #[must_use]
    pub fn manifest(&self, id: &str) -> Option<PluginManifest> {
        self.slots
            .lock()
            .ok()?
            .get(id)
            .map(|slot| slot.manifest.clone())
    }

    /// Installs the transport for `id` (the daemon wires the stdio
    /// transport at load; tests and the demo wire scripts).
    pub fn set_transport(&self, id: &str, transport: Arc<dyn PluginTransport>) {
        if let Ok(mut slots) = self.slots.lock()
            && let Some(slot) = slots.get_mut(id)
        {
            slot.transport = Some(transport);
        }
    }

    /// The global kill switch (T3): `false` denies every request for
    /// every plugin until re-enabled.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    /// The per-plugin enable flag (T3).
    pub fn set_plugin_enabled(&self, id: &str, enabled: bool) {
        if let Ok(mut slots) = self.slots.lock()
            && let Some(slot) = slots.get_mut(id)
        {
            slot.enabled = enabled;
        }
    }

    /// Records consent under `manifest`'s live fingerprint (T3).
    pub fn grant_consent(&self, manifest: &PluginManifest) {
        if let Ok(mut consent) = self.consent.lock() {
            consent.insert(manifest.id.clone(), PluginFingerprint::of(manifest));
        }
    }

    /// Clears the recorded consent for `id` (the user said stop); the
    /// next request re-prompts.
    pub fn revoke_consent(&self, id: &str) {
        if let Ok(mut consent) = self.consent.lock() {
            consent.remove(id);
        }
    }

    /// Clears the quarantine flag and the failure streak for `id`
    /// (T3: the operator's repair path). Returns `false` for an unknown
    /// plugin.
    pub fn reset_quarantine(&self, id: &str) -> bool {
        let Ok(mut slots) = self.slots.lock() else {
            return false;
        };
        let Some(slot) = slots.get_mut(id) else {
            return false;
        };
        slot.quarantined = false;
        slot.consecutive_failures = 0;
        true
    }

    /// Asks the plugin to invoke one of its declared actions (T2, the
    /// live actions extension point).
    pub fn call_action(&self, id: &str, action: &str, arg_json: &str) -> PluginDecision {
        self.gated_request(
            id,
            |caps| caps.allows_action(action),
            PluginDenyReason::ActionNotDeclared,
            "action.invoke",
            &serde_json::json!({ "action": action, "arg": arg_json }),
        )
    }

    /// Delivers one event to a plugin that declared it (T2).
    pub fn deliver_event(&self, id: &str, event: &str, payload_json: &str) -> PluginDecision {
        self.gated_request(
            id,
            |caps| caps.allows_event(event),
            PluginDenyReason::EventNotDeclared,
            "event",
            &serde_json::json!({ "event": event, "payload": payload_json }),
        )
    }

    /// Asks the plugin to fetch from one exact declared host (T1's
    /// network capability, enforced at the daemon boundary — the
    /// plugin never names its own destinations).
    pub fn request_network(&self, id: &str, host: &str, params_json: &str) -> PluginDecision {
        self.gated_request(
            id,
            |caps| caps.allows_host(host),
            PluginDenyReason::HostNotDeclared,
            "fetch",
            &serde_json::json!({ "host": host, "params": params_json }),
        )
    }

    /// Asks the plugin to write inside one declared directory (T1's
    /// filesystem scope; component-boundary containment).
    pub fn write_file(&self, id: &str, path: &str, content_json: &str) -> PluginDecision {
        self.gated_request(
            id,
            |caps| caps.allows_write_to(path),
            PluginDenyReason::WriteOutsideDeclaredDirs,
            "fs.write",
            &serde_json::json!({ "path": path, "content": content_json }),
        )
    }

    /// Every slot's status snapshot, ordered by id (T3).
    #[must_use]
    pub fn status(&self) -> Vec<PluginStatus> {
        let Ok(slots) = self.slots.lock() else {
            return Vec::new();
        };
        slots
            .values()
            .map(|slot| PluginStatus {
                id: slot.manifest.id.clone(),
                name: slot.manifest.name.clone(),
                version: slot.manifest.version.clone(),
                negotiated_api: slot.negotiated_api,
                enabled: slot.enabled,
                healthy: !slot.quarantined && slot.consecutive_failures == 0,
                quarantined: slot.quarantined,
                consecutive_failures: slot.consecutive_failures,
                provides: slot
                    .manifest
                    .provides
                    .iter()
                    .map(|point| point.as_str().to_string())
                    .collect(),
            })
            .collect()
    }

    /// The per-plugin counters snapshot (T3).
    #[must_use]
    pub fn metrics_snapshot(&self) -> BTreeMap<String, PluginCounters> {
        let Ok(slots) = self.slots.lock() else {
            return BTreeMap::new();
        };
        slots
            .iter()
            .map(|(id, slot)| (id.clone(), slot.counters))
            .collect()
    }

    /// Every declared extension-point registration (T2), ordered by
    /// (plugin, point).
    #[must_use]
    pub fn registrations(&self) -> Vec<PluginRegistration> {
        let Ok(slots) = self.slots.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (id, slot) in slots.iter() {
            for point in &slot.manifest.provides {
                out.push(PluginRegistration {
                    plugin: id.clone(),
                    point: point.as_str().to_string(),
                });
            }
        }
        out
    }

    /// The gate chain + exchange for one request (A2 then A1, in that
    /// order: the capability gate never touches the process). The
    /// closure `declared` checks the request against the manifest's
    /// capabilities.
    fn gated_request(
        &self,
        id: &str,
        declared: impl Fn(&braid_model::plugins::PluginCapabilities) -> bool,
        not_declared: PluginDenyReason,
        method: &str,
        params: &serde_json::Value,
    ) -> PluginDecision {
        let denied = |reason| PluginDecision::Denied {
            plugin: id.to_string(),
            reason,
        };
        // The global kill switch (T3) — the first gate, before the slot
        // is even read.
        if !self.enabled.load(Ordering::SeqCst) {
            return denied(PluginDenyReason::KillSwitch);
        }
        let Ok(mut slots) = self.slots.lock() else {
            // Poisoned lock: fail closed (the M180 posture).
            return denied(PluginDenyReason::ManifestInvalid);
        };
        let Some(slot) = slots.get_mut(id) else {
            return denied(PluginDenyReason::UnknownPlugin);
        };
        if !slot.enabled {
            return Self::record_deny(slot, id, PluginDenyReason::PluginDisabled);
        }
        // Quarantine (T1 lifecycle): a slot past its budget is denied
        // without another spawn.
        if slot.quarantined {
            return Self::record_deny(slot, id, PluginDenyReason::Quarantined);
        }
        // Consent (T3, the M180 semantics): first run or fingerprint
        // drift re-prompts.
        match self.consent.lock() {
            Ok(consent) => match consent.get(id) {
                None => return Self::record_deny(slot, id, PluginDenyReason::NeedsConsent),
                Some(recorded) if *recorded != slot.fingerprint => {
                    return Self::record_deny(slot, id, PluginDenyReason::ConsentDrift);
                }
                Some(_) => {}
            },
            // Poisoned consent ledger: fail closed.
            Err(_) => return Self::record_deny(slot, id, PluginDenyReason::NeedsConsent),
        }
        // Capability gate (A2).
        if !declared(&slot.manifest.capabilities) {
            return Self::record_deny(slot, id, not_declared);
        }
        // Payload cap (INV-13).
        let params_text = params.to_string();
        if params_text.len() > MAX_REQUEST_BYTES {
            return Self::record_deny(slot, id, PluginDenyReason::PayloadLimit);
        }

        // The exchange (T4 negotiation + A1 isolation). The initialize
        // reply must advertise the negotiated version, else the
        // exchange fails closed.
        slot.counters.calls += 1;
        metrics::increment("plugin.calls", &[("plugin", id)], 1);
        let initialize = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": slot.negotiated_api,
                "clientInfo": { "name": "braid-daemon", "version": env!("CARGO_PKG_VERSION") },
            },
        });
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": method,
            "params": params,
        });
        let Some(transport) = slot.transport.clone() else {
            return Self::record_failure(
                slot,
                id,
                PluginFailureReason::Transport("no transport installed".into()),
            );
        };
        let outcome = transport.transact(&[
            initialize.to_string(),
            serde_json::to_string(&request).unwrap_or_default(),
        ]);
        match outcome {
            Err(err) => {
                let reason = match err {
                    PluginTransportError::Timeout => PluginFailureReason::Timeout,
                    PluginTransportError::ChildCrashed { code } => {
                        PluginFailureReason::Crashed { code }
                    }
                    PluginTransportError::OutputLimit { limit } => {
                        PluginFailureReason::OutputLimit { limit }
                    }
                    PluginTransportError::Protocol(detail) => PluginFailureReason::Protocol(detail),
                    PluginTransportError::Transport(detail) => {
                        PluginFailureReason::Transport(detail)
                    }
                };
                Self::record_failure(slot, id, reason)
            }
            Ok(replies) => {
                // The handshake reply (line 1) must advertise the
                // negotiated version (T4: fail closed); the request
                // reply (line 2) is the outcome.
                let Some(handshake) = replies.first() else {
                    return Self::record_failure(
                        slot,
                        id,
                        PluginFailureReason::Protocol("the exchange returned no replies".into()),
                    );
                };
                if let Err(reason) = Self::checked_reply(handshake, slot.negotiated_api) {
                    return Self::record_failure(slot, id, reason);
                }
                let Some(reply) = replies.get(1) else {
                    return Self::record_failure(
                        slot,
                        id,
                        PluginFailureReason::Protocol(
                            "the exchange returned no request reply".into(),
                        ),
                    );
                };
                // Success: the failure streak resets (the budget counts
                // consecutive failures, not lifetime ones).
                slot.consecutive_failures = 0;
                PluginDecision::Ran {
                    plugin: id.to_string(),
                    reply: reply.clone(),
                }
            }
        }
    }

    /// Validates the handshake reply's protocol version (T4: fail
    /// closed on a mismatch) — the shared tail of every exchange.
    fn checked_reply(reply: &str, negotiated: u32) -> Result<(), PluginFailureReason> {
        let parsed: serde_json::Value = serde_json::from_str(reply.trim())
            .map_err(|err| PluginFailureReason::Protocol(err.to_string()))?;
        let version = parsed
            .get("result")
            .and_then(|result| result.get("protocolVersion"))
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                PluginFailureReason::Protocol("the handshake carries no protocolVersion".into())
            })?;
        if version == u64::from(negotiated) {
            Ok(())
        } else {
            Err(PluginFailureReason::Protocol(format!(
                "the plugin advertised protocol version {version}, the negotiated version is {negotiated}"
            )))
        }
    }

    /// Records a pre-transport denial on the slot's counters and the
    /// metrics facade. An associated function (not a method) because the
    /// slot guard already borrows the host's slot map.
    fn record_deny(slot: &mut PluginSlot, id: &str, reason: PluginDenyReason) -> PluginDecision {
        slot.counters.denied += 1;
        metrics::increment(
            "plugin.denied",
            &[("plugin", id), ("reason", reason.as_str())],
            1,
        );
        PluginDecision::Denied {
            plugin: id.to_string(),
            reason,
        }
    }

    /// Records a post-transport failure: increments the streak,
    /// quarantines past the budget (T1), and reports
    /// [`PluginDecision::Failed`]. Associated for the same borrow
    /// reason as [`PluginHost::record_deny`].
    fn record_failure(
        slot: &mut PluginSlot,
        id: &str,
        reason: PluginFailureReason,
    ) -> PluginDecision {
        slot.counters.failures += 1;
        slot.consecutive_failures = slot.consecutive_failures.saturating_add(1);
        if slot.consecutive_failures >= slot.manifest.limits.restart_budget {
            slot.quarantined = true;
            metrics::increment("plugin.quarantined", &[("plugin", id)], 1);
        }
        metrics::increment("plugin.failures", &[("plugin", id)], 1);
        PluginDecision::Failed {
            plugin: id.to_string(),
            reason,
        }
    }
}

impl Default for PluginHost {
    fn default() -> Self {
        Self::new()
    }
}
