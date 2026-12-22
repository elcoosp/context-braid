//! Mechanical M1 A3 split: the ASP report handler and the durable store
//! batch emitter moved verbatim out of `actors/registry.rs` so both files
//! stay under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). Public paths are unchanged:
//! `registry.rs` imports these helpers from here.

use crate::actors::effects::Effect;
use crate::actors::registry::RegistryMsg;
use crate::state::DaemonState;
use braid_model::remote_host::{HostToken, RemoteAdmission, RemoteHostId};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// Emits the M13 durable mirror ops as one fire-and-forget store batch (no
/// actor-side blocking, INV-01); a no-op when the batch or the store is
/// absent.
pub(crate) async fn send_store_batch(
    st: &DaemonState,
    effects: &mpsc::Sender<Effect>,
    ops: Vec<braid_store::WriteOp>,
) {
    if ops.is_empty() || st.store.is_none() {
        return;
    }
    let _ = effects.send(Effect::StoreBatch { ops }).await;
}

/// Applies one `asp.report` (M54 T2): the ASP registry validates and books
/// the session, expired sessions' tabs are closed, and the synthesized tab
/// flows through the same sync pipeline browser tabs use — dashboard
/// visibility, menu-bar refresh and exactly-once notifications (M54 A1,
/// INV-14) with no duplicated policy code.
pub(crate) async fn process_asp_report(
    st: &mut DaemonState,
    params: braid_proto::v2::AspReportParams,
    repo: Option<PathBuf>,
    uid: Option<u32>,
    remote_host: Option<String>,
    effects: &mpsc::Sender<Effect>,
    reply: oneshot::Sender<Result<braid_proto::v2::AspReportResult, String>>,
) {
    let now = st.platform.clock.now_millis();
    let url = params.url.clone();
    match st
        .asp
        .apply_report(&params, repo.as_deref(), url.as_deref(), uid, now)
    {
        Ok(mut applied) => {
            let mut ops: Vec<braid_store::WriteOp> = Vec::new();
            // M72 T1 (`docs/milestones/M72.md`): the ASP report derives its
            // CLI session — the stable id keys on the reporter's session
            // id, so a restart of the agent keeps the identity (A1).
            if let Some(record) = st.session_registry.observe(
                &crate::agent_sessions::SessionSeed {
                    kind: &braid_model::session_identity::SessionKind::Cli,
                    agent_id: &params.agent,
                    profile: braid_proto::DEFAULT_PROFILE_ID,
                    conversation: &params.session_id,
                    repo: applied.repo_name.as_deref(),
                    title: params.title.as_deref(),
                },
                now,
            ) {
                match crate::agent_sessions::session_upsert_op(record) {
                    Ok(op) => ops.push(op),
                    Err(err) => tracing::warn!("asp session mirror op failed: {err}"),
                }
            }
            // Sessions the lazy sweep expired leave the cockpit (T3).
            for (agent, session_id) in &applied.expired {
                let tab_ops = crate::sync::process_tab_closed(
                    st,
                    agent,
                    braid_proto::DEFAULT_PROFILE_ID,
                    0,
                    crate::asp::stable_tab_id(session_id),
                );
                ops.extend(tab_ops);
            }
            // The resolved repo anchors the binding before the first
            // dashboard build sees the tab (the assembly re-learns it later).
            if let Some(repo_name) = &applied.repo_name {
                let learn = vec![crate::asp::asp_repo_match(
                    &params.agent,
                    &params.session_id,
                    repo_name,
                )];
                ops.extend(st.learn_repo_matches(&learn, now));
            }
            // M153: every report with a bound repository feeds the capture
            // seam — mid-turn sightings anchor the turn base, the boundary
            // (the session leaving `Working`) snaps the artifact. The
            // signal is captured before the tab moves into the sync
            // pipeline and published after; with no subscriber (capture
            // off) the ring simply drops it.
            let turn_signal =
                applied
                    .repo_path
                    .as_ref()
                    .map(|repo| crate::cli_capture::CliTurnSignal {
                        session_id: params.session_id.clone(),
                        agent: params.agent.clone(),
                        repo: repo.clone(),
                        branch: applied.tab.branch.clone(),
                        boundary: applied.turn_boundary,
                        at_ms: now,
                    });
            // M209 T2: the tab carries the remote host so both focus paths
            // (the `terminal.focus` route and the jump decision) resolve the
            // local `ssh <host>` tab — A1's "the correct local terminal".
            applied.tab.remote_host = remote_host;
            ops.extend(crate::sync::process_report_tabs(st, vec![applied.tab]));
            if let Some(signal) = turn_signal {
                st.cli_turns.publish(&signal);
            }
            crate::menubar::maybe_refresh_raycast_menubar(st);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(applied.result));
        }
        Err(rejection) => {
            let _ = reply.send(Err(rejection.to_wire_string()));
        }
    }
}

/// Applies one remote `asp.report` (M209 T1/T3, `docs/milestones/M209.md`):
/// the SSH-forwarded ingress parsed the host + token; the actor admits the
/// reporter against the live [`braid_model::remote_host::RemoteHostPolicy`],
/// rate-limits per host, rewrites the agent id to carry the host (so the
/// identity grammar never collides with a local session — A2 anti-spoof),
/// resolves the repo alias (A1) and then delegates to [`process_asp_report`]
/// so the session surfaces through the same pipeline a local report uses.
pub(crate) async fn process_asp_remote_report(
    st: &mut DaemonState,
    host: RemoteHostId,
    token: HostToken,
    mut params: braid_proto::v2::AspReportParams,
    effects: &mpsc::Sender<Effect>,
    reply: oneshot::Sender<Result<braid_proto::v2::AspReportResult, String>>,
) {
    let now = st.platform.clock.now_millis();
    // A2: refuse untrusted/disabled/wrong-token reporters before any state
    // mutation. Reuses the M5 `E2001` transport-auth code so the reporter
    // client surfaces the same remedy as a foreign-uid peer.
    if let RemoteAdmission::Refuse(reason) = st.remote_hosts.admit(&host, Some(&token)) {
        let _ = reply.send(Err(format!(
            "E2001 remote host {host} refused ({reason:?}); see M209 A2"
        ))); // refuse the untrusted remote reporter; nothing to handle.
        return;
    }
    // T3: per-host token bucket — one runaway host cannot starve the daemon.
    if !st.remote_rates.take(&host, now) {
        let _ = reply.send(Err(
            "E4005 remote host rate limited; slow the reporter (M209 T3)".to_string(),
        ));
        return;
    }
    // A1: the repo alias the cockpit groups the session under; A2: the agent
    // id carries the host so `cli:{agent}@{host}|{conversation}` is distinct
    // from a local session with the same conversation id.
    let repo = st
        .remote_hosts
        .resolve_repo_alias(&host)
        .map(|alias| PathBuf::from(alias.as_str()));
    params.agent = format!("{}@{}", params.agent, host);
    // apply_report requires a verified uid; remote reporters have no local
    // uid, so a stable FNV-1a of the host stands in (the per-host bucket
    // above is the real bound; this keeps the per-uid map from refusing).
    let synthetic_uid = stable_remote_uid(&host);
    process_asp_report(
        st,
        params,
        repo,
        Some(synthetic_uid),
        Some(host.as_str().to_string()),
        effects,
        reply,
    )
    .await;
}

/// Deterministic FNV-1a 32-bit of `host` — the synthetic per-uid key a remote
/// reporter uses in the ASP rate map (stable within a run so one host maps to
/// one bucket; the per-host [`crate::remote_ingress::RemoteReporterRates`] is
/// the primary bound).
#[must_use]
fn stable_remote_uid(host: &RemoteHostId) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in host.as_str().as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Resolves a `vscode-remote://` hint to the repo it binds to (M210 T1,
/// `docs/milestones/M210.md`): the repo alias via the live `[remote]` trust
/// policy (A1: the dev container binds to the right repo) and the forge ref
/// via the report's remote URL (T2). Alias-less hosts bind to their forge
/// repo segment; an untrusted host resolves neither and the session surfaces
/// unbound (INV-15 honest state). Pure map lookup + URL parse — no I/O, so
/// it stays on the actor (INV-01).
#[must_use]
pub(crate) fn resolve_remote_hint(
    st: &DaemonState,
    workspace: &braid_platform::workspace_parse::RemoteWorkspace,
    remote_url: Option<&str>,
) -> Option<PathBuf> {
    use braid_git::remote_workspace::RemoteWorkspaceResolver as _;
    let resolved = braid_git::remote_workspace::RemoteWorkspaceResolverImpl::new(
        std::sync::Arc::clone(&st.remote_hosts),
    )
    .resolve(workspace, remote_url);
    resolved
        .repo_alias
        .map(|alias| PathBuf::from(alias.as_str()))
        .or_else(|| {
            resolved
                .forge_ref
                .as_ref()
                .map(|forge| PathBuf::from(format!("{}/{}", forge.owner, forge.repo)))
        })
}

/// Admin/seam message group: off-actor pipeline inputs, scanner and audit
/// seams, and the shutdown persist.
pub async fn process_admin_msg(
    st: &mut DaemonState,
    msg: RegistryMsg,
    effects: &mpsc::Sender<Effect>,
) {
    match msg {
        RegistryMsg::DashboardInputs { reply } => {
            let _ = reply.send(st.dashboard_inputs());
        }
        RegistryMsg::LearnMatches { matches } => {
            let ops = st.learn_repo_matches(&matches, st.platform.clock.now_millis());
            send_store_batch(st, effects, ops).await;
        }
        RegistryMsg::ValidationDeps { reply } => {
            let _ = reply.send((st.config.clone(), Arc::clone(&st.discovery)));
        }
        RegistryMsg::OpenTarget {
            canonical,
            as_editor,
            reply,
        } => {
            // M59 T2/T3 (`docs/milestones/M59.md`): the favorite resolves
            // against the registry *and* the user-defined editors — a
            // registry editor keeps the `open -a`/CLI-probe path, a custom
            // editor launches through its validated argv template (direct
            // spawn, never a shell). An unknown favorite answers the coded
            // `E3003` instead of silently falling back to Zed.
            let effect = if as_editor {
                match braid_platform::editor::resolve_editor_choice(
                    &st.config.editor.favorite,
                    &st.config.editor.custom,
                ) {
                    Ok(braid_platform::editor::EditorChoice::Custom(template)) => {
                        Effect::OpenEditorCommand {
                            argv: template.launch_argv(&canonical),
                            path: canonical,
                            reply,
                        }
                    }
                    Ok(braid_platform::editor::EditorChoice::Registry(_)) => Effect::OpenEditor {
                        favorite: st.config.editor.favorite.clone(),
                        path: canonical,
                        reply,
                    },
                    Err(reason) => {
                        let _ = reply.send(Err(format!("E3003: {reason}")));
                        return;
                    }
                }
            } else {
                // M57 T4 (`docs/milestones/M57.md`): the configured
                // preferred terminal replaces the hard-coded Terminal.app —
                // the registry entry's bundle builds the `open -a` argv; an
                // unknown configured id answers the coded `E3003`.
                match braid_platform::terminal::resolve_terminal(&st.config.terminals.default)
                    .and_then(|entry| {
                        braid_platform::terminal::open_flow(entry, &canonical.to_string_lossy())
                            .map(|flow| flow.act_template)
                    }) {
                    Ok(argv) => Effect::OpenTerminalCommand {
                        argv,
                        path: canonical,
                        reply,
                    },
                    Err(reason) => {
                        let _ = reply.send(Err(format!("E3003: {reason}")));
                        return;
                    }
                }
            };
            let _ = effects.send(effect).await;
        }
        RegistryMsg::FocusTerminal {
            tty,
            pid,
            remote_host,
            reply,
        } => {
            // M57 T1/T2: the spawns (process sweep, query, raise) run on the
            // effects executor — the actor stays I/O-free (INV-01). M209 T2:
            // a remote-host address resolves through the same sweep on the
            // executor side.
            let _ = effects
                .send(Effect::TerminalFocus {
                    terminal: st.config.terminals.default.clone(),
                    tty,
                    pid,
                    remote_host,
                    reply: Some(reply),
                })
                .await;
        }
        RegistryMsg::SetScanner { discovery } => {
            st.discovery = discovery;
        }
        RegistryMsg::RecordPeerAudit { audit } => {
            st.record_peer_audit(audit);
        }
        RegistryMsg::PeerAuditRing { reply } => {
            let _ = reply.send(st.peer_audit_ring());
        }
        RegistryMsg::PersistNow { reply } => {
            persist_now_arm(st, effects, reply).await;
        }
        RegistryMsg::TabClosed {
            browser,
            profile_id,
            window_id,
            tab_id,
            reply,
        } => {
            let ops = crate::sync::process_tab_closed(st, &browser, &profile_id, window_id, tab_id);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(());
        }
        RegistryMsg::BrowserRestarted {
            browser,
            profile_id,
            reply,
        } => {
            let mut ops = st.bump_browser_epoch_in(&browser, &profile_id);
            ops.push(st.browser_epochs_op());
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(());
        }
        RegistryMsg::FlushStore { reply } => {
            let _ = effects.send(Effect::StoreFlush { reply }).await;
        }
        RegistryMsg::ApplyReloadedConfig { config, reply } => {
            // M14 T3/A2: deduplicate self-writes, apply, wake subscribers.
            let changed = st.config != config;
            if changed {
                st.config = config;
                st.mark_dashboard_changed();
                // M51 T3 (`docs/milestones/M51.md`): `config.changed` is the
                // authoritative push; it carries the auto-download flag so
                // the extension can act without the deprecated payload-less
                // shape. Field layout mirrors the v2 shim's event data
                // (`shim.rs`: keys + auto_download_zip), so the v1 line and
                // the v2 envelope agree.
                let event = serde_json::json!({
                    "type": "config.changed",
                    "keys": ["auto_download_zip"],
                    "auto_download_zip": st.config.auto_download_zip,
                });
                if let Ok(json) = serde_json::to_string(&event) {
                    let _ = effects.send(Effect::PushJson(json)).await;
                }
            }
            let _ = reply.send(changed);
        }
        RegistryMsg::AspReport {
            params,
            repo,
            uid,
            remote,
            reply,
        } => {
            let repo = repo.or_else(|| {
                remote
                    .as_ref()
                    .and_then(|ws| resolve_remote_hint(st, ws, params.url.as_deref()))
            });
            process_asp_report(st, params, repo, uid, None, effects, reply).await;
        }
        RegistryMsg::AspRemoteReport {
            host,
            token,
            params,
            reply,
        } => {
            // M209 T1/T3 (`docs/milestones/M209.md`): a report arriving over
            // the SSH-forwarded ingress — admit against the live trust policy,
            // rate-limit per host, resolve the repo alias, then reuse the
            // local `asp.report` pipeline so the session surfaces identically.
            process_asp_remote_report(st, host, token, params, effects, reply).await;
        }
        RegistryMsg::ApplyRemoteHosts { policy, reply } => {
            // M209 T3 + M14 T3: swap the trust policy so the ingress consults
            // the reloaded `[remote]` registry on the next frame.
            let changed = !Arc::ptr_eq(&policy, &st.remote_hosts);
            st.remote_hosts = policy;
            let _ = reply.send(changed); // M209: confirm the policy swap.
        }
        RegistryMsg::ApplyMatchEmbeddingPolicy { enabled, reply } => {
            // M190 T3 + M14 T3: swap the `[matching].embedding_signal`
            // opt-in so the next dashboard assembly attaches (or drops)
            // the vocabulary-embedding channel; the index invalidates its
            // cache on a flip.
            let changed = st.match_embeddings.enabled() != enabled;
            st.match_embeddings.set_enabled(enabled);
            let _ = reply.send(changed); // M190: confirm the policy swap.
        }
        RegistryMsg::ReceiptsSeen { repo, reply } => {
            // M77 T3: record the visit and persist the bounded mirror (the
            // browser-epochs pattern — one JSON setting).
            let now = st.platform.clock.now_millis();
            let ops = st.mark_receipts_seen(&repo, now);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(braid_proto::v2::ReceiptsSeenResult {
                repo,
                seen_at_ms: now,
            }));
        }
        RegistryMsg::CatalogueView { reply } => {
            let _ = reply.send(st.catalogue.clone());
        }
        RegistryMsg::RecordCatalogue { repos, reply } => {
            let changed = record_catalogue_arm(st, effects, repos).await;
            let _ = reply.send(changed);
        }
        RegistryMsg::DiscoveryInputs { reply } => {
            let _ = reply.send(crate::catalogue::discovery_inputs_from(
                &st.config, &st.home,
            ));
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// `persist_now` arm: queue a plain config persist and forward the result.
async fn persist_now_arm(
    st: &DaemonState,
    effects: &mpsc::Sender<Effect>,
    reply: oneshot::Sender<Result<Vec<String>, String>>,
) {
    let _ = effects
        .send(Effect::PersistConfig {
            config: Box::new(st.config.clone()),
            path: st.config_path.clone(),
            keys: Vec::new(),
            reply,
        })
        .await;
}

/// H-054 `set_repos_root` arm: apply the root change (H-026 pure mutation)
/// and persist through the executor, forwarding the outcome.
pub async fn set_repos_root_arm(
    st: &mut DaemonState,
    effects: &mpsc::Sender<Effect>,
    root_dir: &str,
    reply: oneshot::Sender<Result<Vec<String>, String>>,
) {
    match crate::commands::apply_set_repos_root(st, root_dir) {
        Ok(()) => {
            let (tx, rx) = oneshot::channel();
            let _ = effects
                .send(Effect::PersistConfig {
                    config: Box::new(st.config.clone()),
                    path: st.config_path.clone(),
                    keys: Vec::new(),
                    reply: tx,
                })
                .await;
            let _ = reply.send(match rx.await {
                Ok(outcome) => outcome,
                Err(_) => Err("effects executor dropped the persist".to_string()),
            });
        }
        Err(err) => {
            let _ = reply.send(Err(format!("{err:#}")));
        }
    }
}

/// M66 T2/A2: replace the catalogue and, when it changed, bump the
/// dashboard version (reflected without a restart) and persist the mirror.
async fn record_catalogue_arm(
    st: &mut DaemonState,
    effects: &mpsc::Sender<Effect>,
    repos: Vec<braid_git::discovery::DiscoveredRepo>,
) -> bool {
    let changed = st.record_catalogue(repos);
    if changed {
        st.mark_dashboard_changed();
        send_store_batch(st, effects, vec![st.catalogue_op()]).await;
    }
    changed
}

/// Runs the executor's `PersistConfig` effect and forwards its outcome to
/// the caller through `map` (the M66 pin/unpin arms answer with their own
/// result type once the durable write landed).
pub async fn persist_and_forward<T>(
    st: &DaemonState,
    effects: &mpsc::Sender<Effect>,
    reply: oneshot::Sender<Result<T, String>>,
    map: impl Fn(()) -> Result<T, String>,
) {
    let (tx, rx) = oneshot::channel();
    let _ = effects
        .send(Effect::PersistConfig {
            config: Box::new(st.config.clone()),
            path: st.config_path.clone(),
            keys: Vec::new(),
            reply: tx,
        })
        .await;
    match rx.await {
        Ok(Ok(_keys)) => {
            let _ = reply.send(map(()));
        }
        Ok(Err(err)) => {
            let _ = reply.send(Err(err));
        }
        Err(_) => {
            let _ = reply.send(Err("effects executor dropped the persist".to_string()));
        }
    }
}

/// Persists the M96 slice-2 root-options write to the file the
/// connection's session pinned (the describe's read-back file); `None`
/// falls back to the registry's own path, then the platform default — the
/// whole-document v2 projection (the M14 machinery's path for structured
/// keys, `repo.set_root`'s precedent). The caller answers with the changed
/// keys once the durable write landed.
pub async fn persist_root_options(
    st: &DaemonState,
    effects: &mpsc::Sender<Effect>,
    path: Option<PathBuf>,
    reply: oneshot::Sender<Result<Vec<String>, String>>,
    changed: Vec<String>,
) {
    let (tx, rx) = oneshot::channel();
    let _ = effects
        .send(Effect::PersistConfig {
            config: Box::new(st.config.clone()),
            path: path.or_else(|| st.config_path.clone()),
            keys: Vec::new(),
            reply: tx,
        })
        .await;
    match rx.await {
        Ok(Ok(_keys)) => {
            let _ = reply.send(Ok(changed));
        }
        Ok(Err(err)) => {
            let _ = reply.send(Err(err));
        }
        Err(_) => {
            let _ = reply.send(Err("effects executor dropped the persist".to_string()));
        }
    }
}
