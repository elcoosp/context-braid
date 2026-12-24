//! The settings family's routing and handlers (M96, `docs/milestones/M96.md`):
//! `config.get`/`set`/`describe`/`root_options.set`/`export`/`import`/`reset`
//! plus the two pane catalogue reads (`platforms.catalogue`,
//! `notifications.policies`). Mechanical M1 A3 split from `methods.rs`/`mod.rs`
//! — the slice-3 obligation the M96 grandfather note tracked
//! (`source_file_budget.rs`: "the `protocol_v2/settings_router.rs` split is
//! tracked for slice 3"). The wire shapes are unchanged; the slice-3 methods
//! (`config.export`/`config.import`/`config.reset`) land here as the one
//! coherent write seam behind the settings window's import/export/reset.

use crate::actors::daemon::RegistryHandle;
use crate::protocol_v2::{RouteOutcome, V2Error, params, result_envelope};
use anyhow::Context as _;
use braid_proto::v2::{
    ConfigDescribeParams, ConfigDescribeResult, ConfigExportParams, ConfigExportResult,
    ConfigGetResult, ConfigImportParams, ConfigImportResult, ConfigResetParams, ConfigResetResult,
    ConfigRootOptionsSetParams, ConfigRootOptionsSetResult, ConfigSetParams, ConfigSetResult,
    NotificationPoliciesResult, PlatformCatalogueResult,
};
use std::path::PathBuf;

/// Routes the settings family (M96 slices 1–3): the config group
/// (`get`/`set`/`describe`), the slice-2 write seam and catalogue reads
/// (`root_options.set`, `platforms.catalogue`, `notifications.policies`)
/// and the slice-3 document seam (`export`/`import`/`reset`) — routed in
/// one place like the other catalogue groups.
pub(crate) async fn route_settings(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
) -> Result<RouteOutcome, V2Error> {
    match method {
        "config.get" => {
            let view = registry.config_view().await.map_err(V2Error::from)?;
            let result = ConfigGetResult {
                auto_download_zip: view.auto_download_zip,
                spotlight_indexing: Some(view.spotlight_indexing),
                favorite_editor: view.favorite_editor,
                notify_when_focused: view.notify_when_focused,
                min_working_ms: view.min_working_ms,
                editors: view.editors,
                paused: Some(view.paused),
                // M114 T1/A2: the sound pipeline's live values (additive
                // reads — an older client ignores them).
                sound_default: Some(view.sound_default),
                sound_per_kind: Some(view.sound_per_kind),
                sound_rate_limit_ms: Some(view.sound_rate_limit_ms),
            };
            result_envelope(v, id, &result)
        }
        "config.set" => {
            let p: ConfigSetParams = params(raw_params)?;
            let result = handle_config_set(registry, &p).await?;
            result_envelope(v, id, &result)
        }
        "config.root_options.set" => {
            let p: ConfigRootOptionsSetParams = params(raw_params)?;
            let result = handle_root_options_set(registry, user_path, &p).await?;
            result_envelope(v, id, &result)
        }
        // M96 T1 (`docs/milestones/M96.md`): the settings panes' honest
        // read — the layered v2 view with per-section source layers, the
        // exact validation problems and the live `config.get` projection.
        // Read scope like `config.get`; the file reads run off the actor
        // (INV-01).
        "config.describe" => {
            let _: ConfigDescribeParams = params(raw_params)?;
            let result = handle_config_describe(registry, user_path).await?;
            result_envelope(v, id, &result)
        }
        // M96 slice 3 (T4): the effective v2 document the describe renders,
        // portable back through `config.import` — a read like the describe
        // (the file reads run off the actor, INV-01).
        "config.export" => {
            let _: ConfigExportParams = params(raw_params)?;
            let result = handle_config_export(user_path).await?;
            result_envelope(v, id, &result)
        }
        // M96 slice 3 (T4): the import write seam — the loader parses and
        // validates before anything moves; a rejected document is the coded
        // `E3003` and neither the live config nor the user file changes.
        "config.import" => {
            let p: ConfigImportParams = params(raw_params)?;
            let result = handle_config_import(registry, user_path, &p.document).await?;
            result_envelope(v, id, &result)
        }
        // M96 slice 3 (T4): restore-defaults — the named sections leave the
        // user document so defaults inherit through the layering; the
        // `[daemon]` transport section is never resettable.
        "config.reset" => {
            let p: ConfigResetParams = params(raw_params)?;
            let result = handle_config_reset(registry, user_path, &p.sections).await?;
            result_envelope(v, id, &result)
        }
        // Both catalogue reads take the empty params object.
        _ => {
            let _: ConfigDescribeParams = params(raw_params)?;
            if method == "platforms.catalogue" {
                let result = handle_platform_catalogue(registry).await?;
                result_envelope(v, id, &result)
            } else {
                let result = handle_notification_policies(registry).await?;
                result_envelope(v, id, &result)
            }
        }
    }
}

/// `config.set` validates through the M0 handler (H-025 `E3003`) and reports
/// the keys that actually changed (§5).
pub(crate) async fn handle_config_set(
    registry: &RegistryHandle,
    p: &ConfigSetParams,
) -> Result<ConfigSetResult, V2Error> {
    // M91 note: the v2 `config.set` params stay schema-frozen (M6/M23
    // drift gates); the "Pause `ContextBraid`" toggle rides the v1
    // `update_config` shim until the next schema revision, so `paused` is
    // `None` here and the flag is only touched over the v1 message.
    // M114: the sound keys ride the same applier — the actor validates the
    // choice forms, per-kind keys and file names (`E3003` on a bad value).
    let update = crate::commands::ConfigUpdate {
        auto_download_zip: p.auto_download_zip,
        favorite_editor: p.favorite_editor.clone(),
        notify_when_focused: p.notify_when_focused,
        terminal: p.terminal.clone(),
        paused: None,
        spotlight_indexing: p.spotlight_indexing,
        sound_default: p.sound_default.clone(),
        sound_per_kind: p.sound_per_kind.clone(),
        sound_rate_limit_ms: p.sound_rate_limit_ms,
        // M117 T2: the Focus map rides the same applier — the actor
        // validates the preset references (`E3003` on an unknown one) and
        // the accepted map applies live + persists.
        focus_map: p.focus_map.clone(),
    };
    let changed = registry
        .update_config(update)
        .await
        .map_err(V2Error::from)?;
    Ok(ConfigSetResult { changed })
}

/// `config.describe` (M96 T1, `docs/milestones/M96.md`: "show effective
/// values and their source layer"): the layered v2 view the settings
/// panes render — per-section provenance from the same loader inputs the
/// M14 watcher merges, the exact validation problems, and the live
/// `config.get` projection the editable controls bind to. The file reads
/// run off the actor (INV-01: blocking work never on the registry task);
/// a load failure degrades to defaults with the exact problem (M14 A1).
pub(crate) async fn handle_config_describe(
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
) -> Result<ConfigDescribeResult, V2Error> {
    // The authoritative in-memory state for the editable keys (INV-15:
    // the panes bind to what the daemon runs, not what a file says).
    let view = registry.config_view().await.map_err(V2Error::from)?;
    let live = ConfigGetResult {
        auto_download_zip: view.auto_download_zip,
        spotlight_indexing: Some(view.spotlight_indexing),
        favorite_editor: view.favorite_editor,
        notify_when_focused: view.notify_when_focused,
        min_working_ms: view.min_working_ms,
        editors: view.editors,
        paused: Some(view.paused),
        // M114 T1/A2: the sound pipeline's live values.
        sound_default: Some(view.sound_default),
        sound_per_kind: Some(view.sound_per_kind),
        sound_rate_limit_ms: Some(view.sound_rate_limit_ms),
    };
    // The layered provenance: reload from the same files the watcher
    // watches (spawn_blocking — INV-01), describe per section, collect
    // the loader's exact errors plus the effective config's validation.
    // The system layer rides `None` exactly like the daemon's own loader
    // and watcher (no system path is resolved anywhere today, M14 T1's
    // machinery stands ready) — `system_path` stays `None`, never a
    // fabricated path (INV-15).
    let user = user_path
        .cloned()
        .unwrap_or_else(crate::server::user_config_path);
    let describe = tokio::task::spawn_blocking(move || {
        let runtime = braid_model::config_v2::RuntimeOverrides::from_env();
        braid_model::config_v2::load_layered_for_paths(None, &user, &runtime).map(|report| {
            let effective = report.effective_config(&runtime);
            let mut problems: Vec<String> = report
                .errors()
                .iter()
                .map(|error| match error.line {
                    Some(ln) => format!("{} (line {ln})", error.message),
                    None => error.message.clone(),
                })
                .collect();
            problems.extend(effective.validate());
            let sections = braid_model::config_v2::ConfigSectionProvenance::describe(
                report
                    .system
                    .as_ref()
                    .and_then(|outcome| outcome.specified()),
                report.user.as_ref().and_then(|outcome| outcome.specified()),
                &runtime,
            );
            ConfigDescribeResult {
                schema_version: effective.schema_version,
                sections,
                problems,
                live,
                user_path: Some(user.to_string_lossy().into_owned()),
                system_path: None,
            }
        })
    })
    .await
    .context("config.describe load task failed")?
    .map_err(V2Error::from)?;
    Ok(describe)
}

/// `config.root_options.set` (M96 T2 slice 2, `docs/milestones/M96.md`:
/// "Repositories: roots, depth, ignore"): the new write seam behind the
/// Repositories pane's per-root editing. The actor validates against the
/// configured roots (`E3003` unknown root, `E3004` bound violation),
/// upserts the M66 `RootOption`, persists through the executor and reports
/// the changed keys — the pane re-reads the describe instead of trusting
/// the local flip (INV-15).
pub(crate) async fn handle_root_options_set(
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
    p: &ConfigRootOptionsSetParams,
) -> Result<ConfigRootOptionsSetResult, V2Error> {
    let changed = registry
        .set_root_options(
            p.root.clone(),
            p.depth,
            p.ignore.clone(),
            user_path.cloned(),
        )
        .await
        .map_err(V2Error::from)?;
    Ok(ConfigRootOptionsSetResult { changed })
}

/// `platforms.catalogue` (M96 T2 slice 2): the M35 single platform registry
/// served over the protocol — agent platforms, browsers and the terminal
/// catalogue with the M57 focus drivers, each row probed for installation
/// exactly like the editor catalogue (M59 T2). A pure read over the
/// actor-owned state; the per-site consent states stay extension-side
/// (M45's deviation note), so none are served here (INV-15).
pub(crate) async fn handle_platform_catalogue(
    registry: &RegistryHandle,
) -> Result<PlatformCatalogueResult, V2Error> {
    registry.platform_catalogue().await.map_err(V2Error::from)
}

/// `notifications.policies` (M96 T2 slice 2: "Notifications: policies (M110)
/// preview"): the effective policy set the delivery paths evaluate,
/// flattened for the pane, plus the M91 pause gate — while paused the set
/// is empty, the honest "nothing will deliver" state (INV-15).
pub(crate) async fn handle_notification_policies(
    registry: &RegistryHandle,
) -> Result<NotificationPoliciesResult, V2Error> {
    registry
        .notification_policies()
        .await
        .map_err(V2Error::from)
}

/// `config.export` (M96 slice 3, `docs/milestones/M96.md` T4: "Import/export
/// settings; reset."): the effective v2 document the describe renders — the
/// same layered read (defaults < user < runtime over the session-pinned
/// user file), serialized as the portable document `config.import` accepts
/// back. A read like the describe: the file reads run off the actor
/// (INV-01) and nothing mutates.
pub(crate) async fn handle_config_export(
    user_path: Option<&PathBuf>,
) -> Result<ConfigExportResult, V2Error> {
    let user = user_path
        .cloned()
        .unwrap_or_else(crate::server::user_config_path);
    let document = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let runtime = braid_model::config_v2::RuntimeOverrides::from_env();
        let report = braid_model::config_v2::load_layered_for_paths(None, &user, &runtime)?;
        report.effective_config(&runtime).to_toml()
    })
    .await
    .context("config.export load task failed")?
    .map_err(V2Error::from)?;
    Ok(ConfigExportResult { document })
}

/// `config.import` (M96 slice 3): the document write seam — the loader
/// parses and validates exactly like the daemon's boot read (a v2 document
/// as `config.export` answers it, a v1 document through the loader's own
/// migration) before anything moves; a rejected document is the coded
/// `E3003` with the exact problem and neither the live config nor the user
/// file changes. An accepted document persists verbatim (the file keeps its
/// shape and comments — v2-only sections like `[mcp]` survive the round
/// trip) and applies live, the way the M14 reload does — no restart (A2).
pub(crate) async fn handle_config_import(
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
    document: &str,
) -> Result<ConfigImportResult, V2Error> {
    let raw = document.to_string();
    let (config, persisted) =
        tokio::task::spawn_blocking(move || braid_model::config_v2::parse_config_document(&raw))
            .await
            .context("config.import parse task failed")?
            .map_err(V2Error::from)?;
    let changed = registry
        .import_config_document(config, persisted, user_path.cloned())
        .await
        .map_err(V2Error::from)?;
    Ok(ConfigImportResult { changed })
}

/// `config.reset` (M96 slice 3, the restore-defaults T1 deferred into the
/// slice's coherent write seam): removes the named v2 sections from the
/// user document so their defaults inherit through the layering — the
/// reset section reads back at the `default` layer and the untouched
/// sections keep their values and comments. An empty `sections` list means
/// the whole settings document; the `[daemon]` transport section is never
/// resettable (the daemon cannot start without it, M14's carry-over rule)
/// and an unknown section is the coded `E3004` params rejection. The
/// edited document re-validates through the same parse the import rides
/// before anything moves, then lands through the same live write seam.
pub(crate) async fn handle_config_reset(
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
    sections: &[String],
) -> Result<ConfigResetResult, V2Error> {
    let user = user_path
        .cloned()
        .unwrap_or_else(crate::server::user_config_path);
    let requested: Vec<String> = sections.to_vec();
    let (config, persisted) = tokio::task::spawn_blocking(
        move || -> anyhow::Result<(braid_model::config_v2::ConfigV2, String)> {
            // The raw user document (absent = the empty document — defaults
            // already inherit, there is nothing to remove).
            let raw = std::fs::read_to_string(&user).unwrap_or_default();
            let names: Vec<&str> = requested.iter().map(String::as_str).collect();
            let edited = braid_model::config_v2::reset_sections_document(&raw, &names)?;
            // A fully emptied document still needs the v2 stamp, or the next
            // boot would read it as a broken v1 attempt (M14 A1's honest
            // problem line) — a stamp-only document layers cleanly to defaults.
            let edited = if edited.trim().is_empty() {
                "schema_version = 2\n".to_string()
            } else {
                edited
            };
            braid_model::config_v2::parse_config_document(&edited)
        },
    )
    .await
    .context("config.reset edit task failed")?
    .map_err(V2Error::from)?;
    let changed = registry
        .import_config_document(config, persisted, user_path.cloned())
        .await
        .map_err(V2Error::from)?;
    Ok(ConfigResetResult { changed })
}
