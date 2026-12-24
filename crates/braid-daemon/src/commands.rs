//! Focus/cycle/jump/config command logic: the pure decision state machines
//! (M10 T2) and their application to the registry state.
//!
//! M10 splits the old blocking handlers in two: `decide_*` functions are pure
//! over an assembled dashboard snapshot (no I/O, no clock, no platform calls)
//! and `apply_*` functions mutate the registry actor's `DaemonState` and
//! return the [`Effect`] the effects executor performs. The blocking
//! dashboard assembly runs off the actor via the H-026 pipeline
//! (`dashboard_offlock`).
//!
//! M71 (`docs/milestones/M71.md`): the project-group commands — the mute
//! cascade (A1), the validated upsert/remove mutations (T2) and the
//! suggester input (T1) — live here beside the config/repo mutations they
//! mirror.

pub use crate::focus_commands::{
    FocusDecision, Frontmost, apply_focus_decision, decide_cycle_target, decide_focus_target,
    decide_jump_alert,
};
use crate::state::DaemonState;
use anyhow::Result;
use braid_platform::NotificationPayload;
use braid_store::WriteOp;

// M70 (`docs/milestones/M70.md`): the corrections + learning appliers live
// in their own module (the M1 A3 source-file budget); the public paths are
// unchanged — this module re-exports them.
// M96 T2 slice 2 (`docs/milestones/M96.md`): the settings-panes'
// catalogue reads live in their own module (the M1 A3 source-file
// budget); the public paths are unchanged — this module re-exports them.
pub use crate::settings_catalogue::{notification_policies, platform_catalogue};

pub use crate::learning_commands::{
    CORRECTIONS_CAP, alias_tokens_for, apply_alias_remove, apply_correction,
    apply_correction_remove, apply_learning_import, apply_learning_reset, learning_export,
};

/// The M13 sink convention for the config write seam: one struct bundles
/// the mutable keys (the IPC `update_config` shim fields plus the M114
/// sound keys) so `apply_update_config` and the actor message stay under
/// the pedantic arity limit.
#[derive(Debug, Clone, Default)]
pub struct ConfigUpdate {
    pub auto_download_zip: Option<bool>,
    pub favorite_editor: Option<String>,
    pub notify_when_focused: Option<bool>,
    pub terminal: Option<String>,
    pub paused: Option<bool>,
    pub spotlight_indexing: Option<bool>,
    /// M114 T1/A2 (`docs/milestones/M114.md`): the sound default choice —
    /// `system` / `silent` / a sound file name (validated like the editor
    /// id, `E3003` on an unknown form).
    pub sound_default: Option<String>,
    /// M114 A2: the per-kind overrides, keyed by the `AlertKind` snake
    /// name — the settings pane sends the edited full map; unknown keys or
    /// malformed file names are the coded `E3003`.
    pub sound_per_kind: Option<std::collections::BTreeMap<String, String>>,
    /// M117 T2 (`docs/milestones/M117.md`: "Settings to map Focus modes to
    /// policy presets"): the edited full Focus map — Focus mode name →
    /// preset name; an entry naming an undefined preset is the coded
    /// `E3003`. Applies live and persists with the section.
    pub focus_map: Option<std::collections::BTreeMap<String, String>>,
    /// M114 T2: the rapid-repeat window in ms.
    pub sound_rate_limit_ms: Option<u64>,
}

/// Pure config mutation (M10 T2): validates and applies an IPC
/// `update_config` payload and reports the keys that actually changed.
/// Persisting is the effects executor's job (M0 H-025/H-016 semantics kept:
/// every accepted field marks the config changed; the `sync_config`
/// broadcast for `auto_download_zip` is emitted by the caller).
///
/// # Errors
///
/// Returns a coded error (`E3003`) when `favorite_editor` or `terminal` is
/// empty or unknown, or — M114 — when a sound choice form, per-kind key or
/// custom file name is invalid, or — M117 — when a Focus-map entry names a
/// preset that is not defined.
pub fn apply_update_config(st: &mut DaemonState, update: &ConfigUpdate) -> Result<Vec<String>> {
    let crate::commands::ConfigUpdate {
        auto_download_zip,
        favorite_editor,
        notify_when_focused,
        terminal,
        paused,
        spotlight_indexing,
        sound_default,
        sound_per_kind,
        sound_rate_limit_ms,
        focus_map,
    } = update;
    let mut changed = Vec::new();
    if let Some(nf) = notify_when_focused
        && st.config.notifications.notify_when_focused != *nf
    {
        st.config.notifications.notify_when_focused = *nf;
        changed.push("notify_when_focused".to_string());
    }
    // M91 T4 (`docs/milestones/M91.md`): the "Pause `ContextBraid`" flag is a
    // persisted config field — the delivery gate reads it through
    // `NotificationsConfig::effective_policies`, so pause survives launchd
    // respawns exactly like the rest of the config.
    if let Some(paused) = paused
        && st.config.notifications.paused != *paused
    {
        st.config.notifications.paused = *paused;
        changed.push("paused".to_string());
    }
    if let Some(auto_dl) = auto_download_zip
        && st.config.auto_download_zip != *auto_dl
    {
        st.config.auto_download_zip = *auto_dl;
        changed.push("auto_download_zip".to_string());
    }
    // M100 T3 (`docs/milestones/M100.md`): the Spotlight donation gate is
    // a persisted config field — the app's indexer reads it back through
    // `config.get`/`config.changed`, so the flip survives respawns like
    // the rest of the privacy switches.
    if let Some(spotlight) = spotlight_indexing
        && st.config.spotlight_indexing != *spotlight
    {
        st.config.spotlight_indexing = *spotlight;
        changed.push("spotlight_indexing".to_string());
    }
    if let Some(editor) = favorite_editor {
        let trimmed = editor.trim().to_string();
        // M59 A1/T2 (`docs/milestones/M59.md`): the favorite validates
        // against the registry *and* the user-defined editors; unknown ids
        // are rejected with the coded `E3003` (REQ-049) that lists the
        // supported set, never silently accepted.
        if let Err(reason) =
            braid_platform::editor::resolve_editor_choice(&trimmed, &st.config.editor.custom)
        {
            return Err(anyhow::Error::new(
                braid_proto::error_codes::CodedError::new(
                    braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                    reason,
                ),
            ));
        }
        if st.config.editor.favorite != trimmed {
            st.config.editor.favorite = trimmed;
            changed.push("favorite_editor".to_string());
        }
    }
    if let Some(terminal) = terminal {
        let trimmed = terminal.trim().to_string();
        // M57 T4 (`docs/milestones/M57.md`): the preferred terminal
        // validates against the terminal registry; unknown ids are rejected
        // with the same coded `E3003` as the editor favorite — never a
        // silent fallback.
        if let Err(reason) = braid_platform::terminal::resolve_terminal(&trimmed) {
            return Err(anyhow::Error::new(
                braid_proto::error_codes::CodedError::new(
                    braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                    reason,
                ),
            ));
        }
        if st.config.terminals.default != trimmed {
            st.config.terminals.default = trimmed;
            changed.push("terminals.default".to_string());
        }
    }
    // M114 T1/A2: the sound keys validate like the editor id — an unknown
    // choice form, an unknown per-kind key or a malformed file name is the
    // coded `E3003` with the actionable reason, never a silent acceptance.
    if let Some(default) = sound_default {
        let choice = parse_sound_choice(default)?;
        if st.config.notifications.sound.default != choice {
            st.config.notifications.sound.default = choice;
            changed.push("notifications.sound.default".to_string());
        }
    }
    if let Some(per_kind) = sound_per_kind {
        let mut mapped = std::collections::BTreeMap::new();
        for (kind, raw) in per_kind {
            if !braid_model::config_notify::ALERT_KIND_NAMES.contains(&kind.as_str()) {
                return Err(anyhow::Error::new(
                    braid_proto::error_codes::CodedError::new(
                        braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                        format!(
                            "notifications.sound.per_kind.{kind}: unknown alert kind (known: {})",
                            braid_model::config_notify::ALERT_KIND_NAMES.join(", ")
                        ),
                    ),
                ));
            }
            mapped.insert(kind.clone(), parse_sound_choice(raw)?);
        }
        if st.config.notifications.sound.per_kind != mapped {
            st.config.notifications.sound.per_kind = mapped;
            changed.push("notifications.sound.per_kind".to_string());
        }
    }
    if let Some(window) = sound_rate_limit_ms {
        if *window == 0 {
            return Err(anyhow::Error::new(
                braid_proto::error_codes::CodedError::new(
                    braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                    "notifications.sound.rate_limit_ms: must be greater than zero",
                ),
            ));
        }
        if st.config.notifications.sound.rate_limit_ms != *window {
            st.config.notifications.sound.rate_limit_ms = *window;
            changed.push("notifications.sound.rate_limit_ms".to_string());
        }
    }
    // M117 T2: the Focus map validates like the sound map — an entry
    // naming a preset that is not defined (or a blank mode key) is the
    // coded `E3003`; an accepted map applies live (the Focus Filter
    // intent can use it on the very next engagement) and persists.
    if let Some(map) = focus_map {
        for (mode, preset) in map {
            if mode.trim().is_empty() {
                return Err(anyhow::Error::new(
                    braid_proto::error_codes::CodedError::new(
                        braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                        "notifications.focus.map: blank Focus mode key".to_string(),
                    ),
                ));
            }
            if !st.config.notifications.focus.presets.contains_key(preset) {
                return Err(anyhow::Error::new(
                    braid_proto::error_codes::CodedError::new(
                        braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                        format!(
                            "notifications.focus.map.{mode}: unknown preset {preset:?} (the map \
                             must name a preset defined under [notifications.focus.presets])"
                        ),
                    ),
                ));
            }
        }
        if st.config.notifications.focus.map != *map {
            st.config.notifications.focus.map = map.clone();
            changed.push("notifications.focus.map".to_string());
        }
    }
    Ok(changed)
}

/// Parses a sound choice from its string form (M114 T1) with the model's
/// shape validation — the coded `E3003` path the config write seam uses.
fn parse_sound_choice(raw: &str) -> Result<braid_model::config_notify::SoundChoice> {
    let choice: braid_model::config_notify::SoundChoice =
        serde_json::from_str(&serde_json::to_string(raw)?).map_err(|err| {
            anyhow::Error::new(braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                format!("notifications.sound: invalid choice form: {err}"),
            ))
        })?;
    if let braid_model::config_notify::SoundChoice::Named(name) = &choice
        && let Err(reason) = braid_model::config_notify::valid_custom_sound_name(name)
    {
        return Err(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                reason,
            ),
        ));
    }
    Ok(choice)
}

/// M114 T2 (`docs/milestones/M114.md`: "In-app preview in settings"): the
/// `sound.preview` applier — builds the localized preview payload for the
/// requested kind, resolves the configured sound (the per-kind choice with
/// the interruption level honored, A1; a preview never opens the T2 rate
/// window — the user initiated it) and returns the stamped payload the
/// caller delivers through the production notifier. The banner IS the
/// preview: it exercises the same stamp the real alerts ride, so the user
/// hears exactly what the alert will sound like.
///
/// # Errors
///
/// Returns an error only for a kind whose per-kind choice cannot resolve
/// (never today: the config write seam validated the choice forms).
pub fn apply_sound_preview(
    st: &mut DaemonState,
    kind: braid_platform::AlertKind,
) -> Result<(NotificationPayload, braid_platform::NotificationSound)> {
    let mut payload = crate::sound::preview_payload(kind);
    let resolved = crate::sound::resolve_alert_sound(
        &st.config.notifications.sound,
        None,
        kind,
        &crate::sound::sound_dirs(&st.home),
    );
    let effective = braid_platform::effective_sound(&resolved, payload.interruption);
    payload.sound = effective.clone();
    Ok((payload, effective))
}

/// Pure repos-root mutation (M10 T2): validates and applies an IPC
/// `set_repos_root` payload (M0 H-054). Persisting is the effects executor's
/// job; the dashboard-version bump wakes subscribers.
///
/// # Errors
///
/// Returns a coded error (`E3002`) when the root is empty.
pub fn apply_set_repos_root(st: &mut DaemonState, root_dir: &str) -> Result<()> {
    let trimmed = root_dir.trim().to_string();
    if trimmed.is_empty() {
        return Err(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::UnknownMethod,
                "root_dir must not be empty",
            ),
        ));
    }
    let expanded = trimmed.strip_prefix("~/").map_or_else(
        || std::path::PathBuf::from(&trimmed),
        |rest| {
            dirs::home_dir()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join(rest)
        },
    );
    st.config.repos.root_dir = trimmed;
    // M8: a new repositories root changes the discovered set entirely.
    st.mark_dashboard_changed();
    tracing::info!(root = %expanded.display(), "repos root updated via set_repos_root");
    Ok(())
}

/// Pins a repository into the catalogue (M66 T3, `docs/milestones/M66.md`):
/// deduplicates against the configured pins; the path arrives validated and
/// canonicalized from the handler layer (`validate_pinnable_repo`).
pub fn apply_repo_pin(st: &mut DaemonState, path: &str) {
    if !st.config.repos.pinned.iter().any(|p| p == path) {
        st.config.repos.pinned.push(path.to_string());
        tracing::info!(path = %path, "repository pinned via repo.add");
    }
    // A1 immediacy: the next assembly sees the repo without a restart.
    st.mark_dashboard_changed();
}

/// Unpins a repository (M66 T3): returns whether a pin was removed so the
/// caller can answer `repo.remove` honestly and skip the persist effect.
pub fn apply_repo_unpin(st: &mut DaemonState, path: &str) -> bool {
    let before = st.config.repos.pinned.len();
    st.config.repos.pinned.retain(|p| p != path);
    let removed = st.config.repos.pinned.len() != before;
    if removed {
        tracing::info!(path = %path, "repository unpinned via repo.remove");
        st.mark_dashboard_changed();
    }
    removed
}

/// The per-root depth cap (`config.root_options.set`, M96 T2 slice 2): the
/// discovery walk is bounded so a fat-fingered depth cannot turn one root
/// into an unbounded crawl (INV-13, the same discipline the M66 engine's
/// own caps keep).
pub const ROOT_OPTIONS_MAX_DEPTH: u32 = 32;

/// The per-root ignore-glob cap: the option list stays bounded like every
/// config list the loader accepts (INV-13).
pub const ROOT_OPTIONS_MAX_GLOBS: usize = 64;

/// Pure config mutation (M96 T2 slice 2, `docs/milestones/M96.md`:
/// "Repositories: roots, depth, ignore"): upserts one root's
/// [`braid_model::config::RootOption`] behind the settings window's new
/// write seam and reports the keys that actually changed. The root must be
/// one of the configured roots (`repos.roots[]` or the v1 `root_dir`,
/// matched by the configured path string exactly like the M66 loader
/// matches) — an unknown root is the coded `E3003` config-value rejection,
/// a bound violation the coded `E3004` params rejection. Persisting is the
/// effects executor's job (the whole-document v2 projection — the M14
/// machinery's path for structured keys, the same one `repo.set_root`
/// rides).
///
/// # Errors
///
/// Returns the coded registry string (`E3003`/`E3004`) for an unknown root
/// or an out-of-bound value; the caller surfaces it as the §9 error
/// envelope.
pub fn apply_root_options(
    st: &mut DaemonState,
    root: &str,
    depth: Option<u32>,
    ignore: &[String],
) -> Result<Vec<String>, String> {
    let trimmed = root.trim();
    if trimmed.is_empty() {
        return Err("E3004: root must not be empty".to_string());
    }
    let configured = st
        .config
        .repos
        .roots
        .iter()
        .chain(std::iter::once(&st.config.repos.root_dir))
        .any(|configured| configured.trim() == trimmed);
    if !configured {
        return Err(format!("E3003: unknown configured root {trimmed:?}"));
    }
    if depth.is_some_and(|value| value > ROOT_OPTIONS_MAX_DEPTH) {
        return Err(format!(
            "E3004: depth must not exceed {ROOT_OPTIONS_MAX_DEPTH} (got {value})",
            value = depth.unwrap_or_default()
        ));
    }
    if ignore.len() > ROOT_OPTIONS_MAX_GLOBS {
        return Err(format!(
            "E3004: ignore must not exceed {ROOT_OPTIONS_MAX_GLOBS} globs (got {})",
            ignore.len()
        ));
    }
    for glob in ignore {
        let trimmed = glob.trim();
        if trimmed.is_empty() {
            return Err("E3004: ignore globs must not be blank".to_string());
        }
        if trimmed.len() > 256 {
            return Err(format!(
                "E3004: ignore glob exceeds the 256-byte bound (got {} bytes)",
                trimmed.len()
            ));
        }
    }
    let globs: Vec<String> = ignore
        .iter()
        .map(|glob: &String| glob.trim().to_string())
        .collect();

    let option = braid_model::config::RootOption {
        path: trimmed.to_string(),
        depth,
        ignore: globs.clone(),
    };
    let changed = if let Some(index) = st
        .config
        .repos
        .root_options
        .iter()
        .position(|existing| existing.path == trimmed)
    {
        let existing = &st.config.repos.root_options[index];
        let depth_changed = existing.depth != option.depth;
        let ignore_changed = existing.ignore != option.ignore;
        st.config.repos.root_options[index] = option;
        let mut keys = Vec::new();
        if depth_changed {
            keys.push(format!("repos.root_options[{trimmed}].depth"));
        }
        if ignore_changed {
            keys.push(format!("repos.root_options[{trimmed}].ignore"));
        }
        keys
    } else {
        st.config.repos.root_options.push(option);
        vec![
            format!("repos.root_options[{trimmed}].depth"),
            format!("repos.root_options[{trimmed}].ignore"),
        ]
    };
    if !changed.is_empty() {
        tracing::info!(root = %trimmed, keys = ?changed, "root options updated via config.root_options.set");
        // A1 immediacy: the next discovery pass walks the new bounds
        // without a restart (M96 A2: no setting requires restart).
        st.mark_dashboard_changed();
    }
    Ok(changed)
}

/// Toggles (or re-arms) the mute window for `repo_name` (pure registry
/// mutation; the dashboard-version bump lives here too) and returns the
/// durable mirror ops (M13 T2: mutes survive a daemon restart). The M110
/// A2 mute default is the configured `notifications.mute_duration_ms`: a
/// request carrying `0` defers to it instead of a hard-coded literal, so
/// every mute entry point applies the same configured window.
pub fn handle_toggle_repo_mute(
    st: &mut DaemonState,
    repo_name: &str,
    duration_ms: u64,
) -> Vec<WriteOp> {
    let now = st.platform.clock.now_millis();
    if st
        .muted_until_ms
        .get(repo_name)
        .copied()
        .is_some_and(|until| until > now)
    {
        st.muted_until_ms.remove(repo_name);
    } else {
        let effective = if duration_ms == 0 {
            st.config.notifications.mute_duration_ms
        } else {
            duration_ms
        };
        st.muted_until_ms
            .insert(repo_name.to_string(), now.saturating_add(effective));
    }
    // M8: mute state feeds `has_alert`, so subscribers must re-diff.
    st.mark_dashboard_changed();
    st.mute_ops(repo_name, now)
}

/// Arms (never clears) the snooze window for `repo_name` from one of the
/// M113 presets (`docs/milestones/M113.md` T2) and returns the durable
/// mirror ops — the notification snooze buttons' handler. The semantics
/// are arm-or-extend (INV-14: re-clicking a snooze button inside the
/// window must never un-silence the repo, and a longer preset extends the
/// bound), unlike `handle_toggle_repo_mute`'s toggle: `tomorrow` resolves
/// through the platform's local-timezone rule (the next day's 09:00), so
/// the bound is computed from the same injected clock the tests pin.
pub fn handle_snooze_repo(
    st: &mut DaemonState,
    repo_name: &str,
    preset: braid_model::snooze::SnoozePreset,
) -> Vec<WriteOp> {
    let now = st.platform.clock.now_millis();
    let until = braid_platform::snooze_until_system(preset, now);
    // Arm-or-extend: an existing live window only ever grows.
    let effective = st
        .muted_until_ms
        .get(repo_name)
        .copied()
        .filter(|&current| current > now)
        .map_or(until, |current| current.max(until));
    st.muted_until_ms.insert(repo_name.to_string(), effective);
    // Snooze state feeds `has_alert` the same way mute does (M8).
    st.mark_dashboard_changed();
    st.mute_ops(repo_name, now)
}

/// M71 A1 (`docs/milestones/M71.md`): "Muting a project mutes all its
/// repos" — arms (or clears, `duration_ms == 0`) the mute window for
/// every member repo of the project in one call. The per-repo ops reuse
/// the M13 mute persistence, so the cascade survives a restart like any
/// repository mute.
///
/// # Errors
///
/// Returns an error message when the project name is unknown (the caller
/// turns it into the coded `E3004` params rejection).
pub fn handle_project_mute(
    st: &mut DaemonState,
    project: &str,
    duration_ms: u64,
) -> Result<(Vec<braid_proto::v2::ProjectMutedRepo>, Vec<WriteOp>), String> {
    let now = st.platform.clock.now_millis();
    let Some(group) = st.project_directory.group_by_name(project).cloned() else {
        return Err(format!(
            "E3004: project '{project}' is not in the directory"
        ));
    };
    let mut rows = Vec::with_capacity(group.repos.len());
    let mut ops = Vec::with_capacity(group.repos.len());
    for repo in &group.repos {
        let until_ms = if duration_ms == 0 {
            st.muted_until_ms.remove(repo);
            0
        } else {
            let until = now.saturating_add(duration_ms);
            st.muted_until_ms.insert(repo.clone(), until);
            until
        };
        rows.push(braid_proto::v2::ProjectMutedRepo {
            repo: repo.clone(),
            muted_until_ms: until_ms,
        });
        ops.push(if duration_ms == 0 {
            WriteOp::ClearMute { repo: repo.clone() }
        } else {
            WriteOp::SetMute {
                repo: repo.clone(),
                until_ms,
            }
        });
    }
    rows.sort_by(|a, b| a.repo.cmp(&b.repo));
    // M8: mute state feeds `has_alert`, so subscribers must re-diff.
    st.mark_dashboard_changed();
    Ok((rows, ops))
}

/// M71 T2 (`docs/milestones/M71.md`): upserts one validated project group
/// (create or edit) and returns the durable mirror op (T4: the store
/// keeps the authority across restarts).
///
/// # Errors
///
/// Returns an error message when the group is invalid or the directory
/// cap is reached (INV-13) — the caller maps it to the coded rejection.
pub fn apply_project_set(
    st: &mut DaemonState,
    group: braid_model::ProjectGroup,
) -> Result<Vec<WriteOp>, String> {
    let now = st.platform.clock.now_millis();
    let mut group = group;
    group.updated_ms = now;
    st.project_directory
        .upsert(group.clone())
        .map_err(|err| format!("E3004: {err}"))?;
    st.mark_dashboard_changed();
    let document = serde_json::to_string(&group)
        .map_err(|err| format!("E5000: serializing the project group failed: {err}"))?;
    Ok(vec![WriteOp::SetProjectGroup {
        group: braid_store::StoredProjectGroup {
            name: group.name,
            document,
            updated_ms: now,
        },
    }])
}

/// M71 T2: removes one project group; `false` when the name was unknown.
/// The dashboard re-diffs (membership changed the ordering, A2).
pub fn apply_project_remove(st: &mut DaemonState, name: &str) -> (bool, Vec<WriteOp>) {
    let removed = st.project_directory.remove(name);
    if removed {
        st.mark_dashboard_changed();
    }
    (
        removed,
        removed
            .then(|| WriteOp::DeleteProjectGroup {
                name: name.to_string(),
            })
            .into_iter()
            .collect(),
    )
}

/// M71 T1: the deterministic group suggestions over the current catalogue
/// (shared parent directories and co-edit patterns; the model suggester
/// also accepts org names, which the catalogue does not carry yet — the
/// forge remote lands with M74's vaulted credentials and plugs in then).
#[must_use]
pub fn suggest_projects(st: &DaemonState) -> Vec<braid_model::ProjectGroup> {
    let now = st.platform.clock.now_millis();
    let repos: Vec<braid_model::RepoDescriptor> = st
        .catalogue
        .iter()
        .map(|repo| braid_model::RepoDescriptor {
            name: repo.name.clone(),
            path: repo.path.clone(),
            org: None,
        })
        .collect();
    braid_model::suggest_groups(&repos, &[], &st.project_directory, now)
}

/// The editor catalogue the settings UIs consume (M59 T2,
/// `docs/milestones/M59.md`): the registry editors plus the user-defined
/// `[editors.custom]` ones, each with the installed flag the platform
/// probe answers — bundle ids through the `LaunchServices` probe, CLI names
/// through the search-path probe. Called from the registry actor's
/// `ConfigView` arm; the probe is a fast capability query (the same class
/// as the AX preflight), not blocking I/O.
#[must_use]
pub fn editor_catalogue(st: &DaemonState) -> Vec<braid_proto::v2::EditorCatalogEntry> {
    let probe = st.platform.apps.as_ref();
    let mut catalogue = Vec::new();
    for entry in braid_platform::platform_registry::EDITORS {
        let installed = match entry.bundle_id {
            Some(bundle) => !probe.installed_apps(&[bundle]).is_empty(),
            None => !probe.executables_on_path(entry.cli_names).is_empty(),
        };
        catalogue.push(braid_proto::v2::EditorCatalogEntry {
            id: entry.id.to_string(),
            label: entry.display_name.to_string(),
            installed,
            custom: false,
        });
    }
    for editor in &st.config.editor.custom {
        let program = editor.command.first().map_or("", String::as_str);
        let installed = if program.contains('/') {
            std::path::Path::new(program).is_file()
        } else {
            !probe.executables_on_path(&[program]).is_empty()
        };
        catalogue.push(braid_proto::v2::EditorCatalogEntry {
            id: editor.id.clone(),
            label: editor.label.clone(),
            installed,
            custom: true,
        });
    }
    catalogue
}

/// M91 T4 (`docs/milestones/M91.md`) — "Pause `ContextBraid`" rides the
/// existing `update_config` seam: the flag is a persisted config field the
/// delivery policy layer reads, so pause survives daemon restarts like the
/// rest of the config.
#[cfg(test)]
mod pause_tests {
    use super::apply_update_config;
    use crate::notify_policy::NotifyGate;
    use crate::state::DaemonState;
    use braid_model::notify_policy::Decision;
    use braid_platform::FakePlatform;
    use std::sync::Arc;
    use tokio::sync::broadcast;

    /// M91 T4: `update_config { paused: true }` records the `paused` key and
    /// flips the config flag; a later `paused: false` resumes and records
    /// again (the changed-keys report drives the `PersistConfig` effect).
    #[test]
    fn paused_rides_update_config_and_reports_changed_keys() {
        let fake = Arc::new(FakePlatform::new());
        let (tx, _) = broadcast::channel(16);
        let mut st = DaemonState::new(braid_model::BraidConfig::default(), tx, fake.handles());

        let changed = apply_update_config(
            &mut st,
            &crate::commands::ConfigUpdate {
                paused: Some(true),
                ..crate::commands::ConfigUpdate::default()
            },
        )
        .expect("pause applies");
        assert_eq!(changed, vec!["paused".to_string()]);
        assert!(st.config.notifications.paused, "state must be paused");

        let resumed = apply_update_config(
            &mut st,
            &crate::commands::ConfigUpdate {
                paused: Some(false),
                ..crate::commands::ConfigUpdate::default()
            },
        )
        .expect("resume applies");
        assert_eq!(resumed, vec!["paused".to_string()]);
        assert!(!st.config.notifications.paused, "state must be resumed");

        // A repeated pause with no change reports no keys (no persist).
        let idle = apply_update_config(&mut st, &crate::commands::ConfigUpdate::default())
            .expect("idempotent");
        assert!(idle.is_empty(), "unchanged pause must not persist");
    }

    /// M91 T4: the delivery gate honours the pause — a paused state
    /// synthesizes no policies, so the decision the notifier would act on
    /// is a suppression for every kind, repo and platform.
    #[test]
    fn paused_gate_suppresses_every_notification() {
        let fake = Arc::new(FakePlatform::new());
        let (tx, _) = broadcast::channel(16);
        let mut st = DaemonState::new(braid_model::BraidConfig::default(), tx, fake.handles());

        let gate = NotifyGate::from_state(&st);
        let awake = gate.decide(
            braid_model::notify_policy::NotificationKind::TurnComplete,
            "demo-repo",
            "chromium",
            "session-1",
            false,
            false,
        );
        assert!(
            !matches!(awake, Decision::Suppress { .. }),
            "the unpaused gate must deliver (legacy policy)"
        );

        let changed = apply_update_config(
            &mut st,
            &crate::commands::ConfigUpdate {
                paused: Some(true),
                ..crate::commands::ConfigUpdate::default()
            },
        )
        .expect("pause");
        assert_eq!(changed, vec!["paused".to_string()]);
        let gate = NotifyGate::from_state(&st);
        for kind in [
            braid_model::notify_policy::NotificationKind::TurnComplete,
            braid_model::notify_policy::NotificationKind::NeedsAttention,
        ] {
            let decision = gate.decide(kind, "demo-repo", "chromium", "session-1", false, false);
            assert!(
                matches!(decision, Decision::Suppress { .. }),
                "a paused gate must suppress {kind:?}"
            );
        }
    }
}
