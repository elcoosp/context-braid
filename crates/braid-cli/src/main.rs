//! The `braid` binary entry point (M19 T1): a thin wrapper over the
//! [`braid_cli::cli`] clap dispatch — daemon, native-messaging host (also
//! via argv0 `braid-host`), the cockpit query/action commands and the
//! maintenance subcommands share one parser and one set of documented exit
//! codes.

fn main() -> anyhow::Result<()> {
    braid_cli::cli::run()
}
