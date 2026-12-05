//! `braid` binary entry point: daemon, native-messaging host (also via argv0
//! `braid-host`), installer, notify and notify-agent subcommands, plus the
//! M15 `logs` reader and the M14 `config` manager.
//!
//! The former monolithic `main.rs` moved into `braid-daemon` (library),
//! `braid-host` (shim library) and `braid-platform` (notification agent) per
//! `docs/milestones/M1.md` T1/T2; the single shipped binary name `braid` is
//! preserved (T4).

use anyhow::Result;

mod config_cmd;
mod installer;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let invoked_as_host = args.first().is_some_and(|a| a.ends_with("braid-host"));
    if invoked_as_host {
        braid_host::run_host_entry();
        return Ok(());
    }
    match args.get(1).map(String::as_str) {
        // H-009: the bootstrap compares this against its recorded release to
        // decide whether a newer binary must be downloaded.
        Some("--version" | "-V" | "version") => {
            println!("braid {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("host") => {
            braid_host::run_host_entry();
            Ok(())
        }
        Some("notify-agent") => run_notify_agent(args.get(2).map(String::as_str)),
        Some("notify") => {
            let repo = args.get(2).map_or("ContextBraid", String::as_str);
            let _subtitle = args.get(3).map_or("Agent Alert", String::as_str);
            let message = args.get(4).map_or("", String::as_str);
            braid_platform::default_handles().notifier.notify(
                &braid_platform::NotificationPayload {
                    repo_name: repo.to_string(),
                    browser: String::new(),
                    window_id: 0,
                    tab_id: 0,
                    url: String::new(),
                    kind: braid_platform::AlertKind::DropInboxZip,
                    raw_title: message.to_string(),
                },
            );
            Ok(())
        }
        Some("install") => {
            let extra: Vec<String> = args.iter().skip(2).cloned().collect();
            installer::install_self(&extra)
        }
        Some("uninstall") => installer::uninstall_self(),
        // M12 T4: operator maintenance for the embedded SQLite store.
        Some("db") => braid_store::cli::run_db_command(args.get(2..).unwrap_or(&[])),
        // M14 T3: layered v2 configuration management.
        Some("config") => config_cmd::run_config_command(args.get(2..).unwrap_or(&[])),
        // M15 T4: read the rotating structured logs
        // (`braid logs [--follow --level L --since 10m --json]`).
        Some("logs") => {
            braid_daemon::logging::query::run_logs_command(args.get(2..).unwrap_or(&[]))
        }
        // M16: installation checks, fixes and the redacted support bundle.
        Some("doctor") => braid_daemon::doctor::run_cli_command(args.get(2..).unwrap_or(&[])),
        // M17 T2: live daemon metrics over the hidden `metrics.get` endpoint.
        Some("stats") => {
            braid_daemon::metrics::stats::run_stats_command(args.get(2..).unwrap_or(&[]))
        }
        // M18 T2/T3: local crash-report inventory and the explicit share link.
        Some("crash") => braid_daemon::crash::cli::run_crash_command(args.get(2..).unwrap_or(&[])),
        Some("daemon") => {
            // M15 T2: `--debug-unsafe` is the explicit redaction bypass.
            let debug_unsafe = args.iter().skip(2).any(|arg| arg == "--debug-unsafe");
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(braid_daemon::run_daemon_with_options(debug_unsafe))
        }
        None => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(braid_daemon::run_daemon())
        }
        Some(_other) => {
            eprintln!(
                "Usage: braid [daemon [--debug-unsafe]|host|install <optional_ext_id>|uninstall|db <check|vacuum|export|reset --yes>|config <get|set|validate|diff|edit>|logs [--follow --level L --since 10m --json]|doctor [--fix --bundle --json]|stats [--watch --json]|crash <list|share>|version]"
            );
            std::process::exit(2);
        }
    }
}

#[cfg(target_os = "macos")]
fn run_notify_agent(initial_payload_json: Option<&str>) -> Result<()> {
    braid_platform::macos::notify::run_notification_agent_app(initial_payload_json);
    Ok(())
}

/// The `UNUserNotificationCenter` agent app only exists on macOS; other targets
/// report the missing capability instead of failing mysteriously.
#[cfg(not(target_os = "macos"))]
fn run_notify_agent(_initial_payload_json: Option<&str>) -> Result<()> {
    eprintln!("braid notify-agent requires macOS (UNUserNotificationCenter)");
    std::process::exit(2);
}
