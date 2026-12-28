//! `braid stats [--watch --json]` (M17 T2, `docs/milestones/M17.md`): the
//! CLI surface of the local metrics registry.
//!
//! The CLI is a separate process from the daemon, so it reads the live
//! registry through the hidden `metrics.get` debug endpoint over the same
//! private Unix socket as every other v2 client: handshake with the `cli`
//! role, one `metrics.get` request, print. `--watch` re-fetches on an
//! interval; `--json` emits the raw result (machine-readable, the e2e test
//! seam). No network destination is ever contacted beyond the local socket
//! (M17 T1: no exporter).

use anyhow::{Context, Result};
use braid_proto::v2::{ClientRole, Envelope, EnvelopeKind, MetricsGetResult, SessionOpenParams};
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// M165 T1: the reliability SLOs ride every text listing; `--slo` narrows
/// the output to the SLO table alone (and `--slo --json` prints the fold).
///
/// # Errors
///
/// Returns an error for unknown flags.
pub fn slo_section(socket: &Path, now_ms: i64) -> Result<Vec<crate::slo::SloStatus>> {
    let metrics = fetch_metrics(socket)?;
    let crash_report_ms = crate::crash::list_reports_for_cli().map_or_else(
        |_| Vec::new(),
        |(_, entries)| {
            entries
                .iter()
                .filter_map(|entry| crash_report_ms(&entry.file))
                .collect::<Vec<i64>>()
        },
    );
    Ok(crate::slo::fold(&crate::slo::SloInputs {
        metrics,
        crash_report_ms,
        now_ms,
    }))
}

/// The epoch-millisecond stamp of an M18 crash report file name
/// (`crash-<ms>-<pid>-<hash>.log`); `None` for anything else.
#[must_use]
pub fn crash_report_ms(file_name: &str) -> Option<i64> {
    let log = file_name.strip_suffix(".log")?;
    let rest = log.strip_prefix("crash-")?;
    let (stamp, _) = rest.split_once('-')?;
    stamp.parse().ok()
}

/// Default `--watch` refresh interval (the e2e-friendly cadence).
pub const WATCH_INTERVAL_MS: u64 = 2_000;

/// One `braid stats` invocation's flags.
#[derive(Debug, Clone)]
pub struct StatsOptions {
    /// `--watch`: keep fetching and printing until interrupted.
    pub watch: bool,
    /// `--json`: print the raw `metrics.get` result.
    pub json: bool,
    /// `--watch` refresh interval.
    pub interval_ms: u64,
    /// `--socket PATH`: socket override (defaults to the configured daemon
    /// socket).
    pub socket_path: Option<PathBuf>,
    /// M165 T1: `--slo` — print only the reliability SLO table (`--slo
    /// --json` prints the fold as JSON).
    pub slo: bool,
}

impl Default for StatsOptions {
    fn default() -> Self {
        Self {
            watch: false,
            json: false,
            interval_ms: WATCH_INTERVAL_MS,
            socket_path: None,
            slo: false,
        }
    }
}

/// Parses `braid stats` flags (everything after the subcommand).
///
/// # Errors
///
/// Returns an error for unknown flags.
pub fn parse_options(args: &[String]) -> Result<StatsOptions> {
    let mut options = StatsOptions::default();
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--watch" => options.watch = true,
            "--json" => options.json = true,
            "--interval" => {
                let value = iter.next().context("--interval requires a value")?;
                options.interval_ms = value.parse().context("--interval expects milliseconds")?;
            }
            "--socket" => {
                let value = iter.next().context("--socket requires a path")?;
                options.socket_path = Some(PathBuf::from(value));
            }
            "--slo" => options.slo = true,
            other => {
                return Err(anyhow::anyhow!(
                    "unknown flag {other:?} (usage: braid stats [--watch [--interval MS]] [--json] [--slo] [--socket PATH])"
                ));
            }
        }
    }
    Ok(options)
}

/// Runs one `braid stats …` command against the live daemon.
///
/// # Errors
///
/// Returns an error when flags are unknown, the daemon socket is unreachable
/// or the endpoint replies with an error envelope.
pub fn run_stats_command(args: &[String]) -> Result<()> {
    let options = parse_options(args)?;
    let socket = match &options.socket_path {
        Some(path) => path.clone(),
        None => configured_socket_path()?,
    };
    loop {
        if options.slo {
            // The crash window is wall-clock: the daemon's M18 report
            // directory names each report by its epoch-ms stamp.
            let slos = slo_section(&socket, now_ms_wall())?;
            print_slos(&slos, options.json)?;
            if !options.watch {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(options.interval_ms.max(100)));
            continue;
        }
        let result = fetch_metrics(&socket)?;
        print_result(&result, options.json)?;
        print_slos(&slo_section(&socket, now_ms_wall())?, false)?;
        if !options.watch {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(options.interval_ms.max(100)));
    }
}

/// The daemon socket path from the effective configuration (the same source
/// the daemon binds and `doctor` reports).
fn configured_socket_path() -> Result<PathBuf> {
    let config_path = braid_model::BraidConfig::config_path()?;
    let config = braid_model::BraidConfig::load_from(&config_path)?;
    Ok(PathBuf::from(config.daemon.socket_path))
}

/// Fetches one `metrics.get` snapshot over the private socket (M17 T2).
///
/// # Errors
///
/// Returns an error when the socket cannot be reached, the handshake or the
/// request fails, or the reply is an error envelope.
pub fn fetch_metrics(socket: &Path) -> Result<MetricsGetResult> {
    let stream = UnixStream::connect(socket)
        .with_context(|| format!("connecting to the daemon socket {}", socket.display()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .context("setting the socket read timeout")?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .context("setting the socket write timeout")?;
    let mut writer = stream.try_clone().context("cloning the socket handle")?;
    let mut reader = BufReader::new(stream);

    // REQ-014: the handshake must be the first v2 request.
    let open = Envelope {
        v: 2,
        id: "stats-open".to_string(),
        kind: EnvelopeKind::Request,
        method: Some("session.open".to_string()),
        event: None,
        params: Some(
            serde_json::to_value(SessionOpenParams {
                role: ClientRole::Cli,
                client_version: Some(env!("CARGO_PKG_VERSION").to_string()),
                accept: vec!["v2".to_string()],
                // M23 T1: the CLI declares its component identity.
                component: Some("cli".to_string()),
                protocol_min: Some("v2".to_string()),
                protocol_max: Some("v2".to_string()),
            })
            .context("serializing session.open params")?,
        ),
        result: None,
        error: None,
        data: None,
        ts: None,
    };
    write_envelope(&mut writer, &open)?;
    let open_reply = read_envelope(&mut reader)?;
    anyhow::ensure!(
        open_reply.kind == EnvelopeKind::Response,
        "handshake failed: {}",
        error_text(&open_reply)
    );

    let request = Envelope {
        v: 2,
        id: "stats-get".to_string(),
        kind: EnvelopeKind::Request,
        method: Some("metrics.get".to_string()),
        event: None,
        params: Some(serde_json::json!({})),
        result: None,
        error: None,
        data: None,
        ts: None,
    };
    write_envelope(&mut writer, &request)?;
    let reply = read_envelope(&mut reader)?;
    anyhow::ensure!(
        reply.kind == EnvelopeKind::Response,
        "metrics.get failed: {}",
        error_text(&reply)
    );
    serde_json::from_value(reply.result.unwrap_or(serde_json::Value::Null))
        .context("parsing the metrics.get result")
}

fn write_envelope(writer: &mut UnixStream, envelope: &Envelope) -> Result<()> {
    let mut line = serde_json::to_string(envelope).context("serializing the request")?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .context("writing the request")?;
    writer.flush().context("flushing the request")
}

fn read_envelope(reader: &mut BufReader<UnixStream>) -> Result<Envelope> {
    let mut line = String::new();
    let read = reader.read_line(&mut line).context("reading the reply")?;
    anyhow::ensure!(read > 0, "the daemon closed the connection before replying");
    serde_json::from_str(line.trim()).context("parsing the reply envelope")
}

fn error_text(envelope: &Envelope) -> String {
    envelope.error.as_ref().map_or_else(
        || "unexpected reply kind".to_string(),
        |error| format!("E{} {}", error.code, error.message),
    )
}

/// Wall-clock now as epoch milliseconds (0 when the clock is before the epoch).
fn now_ms_wall() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Prints the M165 T1 reliability SLO table — JSON for `--json`, one
/// verdict line per objective otherwise.
fn print_slos(slos: &[crate::slo::SloStatus], json: bool) -> Result<()> {
    use std::io::Write as _;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if json {
        #[derive(serde::Serialize)]
        struct SloRow<'a> {
            id: &'a str,
            target: &'a str,
            measured: &'a str,
            verdict: &'a str,
            remedy: &'a str,
        }
        let rows: Vec<SloRow<'_>> = slos
            .iter()
            .map(|slo| SloRow {
                id: slo.id,
                target: slo.target,
                measured: slo.measured.as_str(),
                verdict: slo.verdict.as_str(),
                remedy: slo.remedy,
            })
            .collect();
        writeln!(out, "{}", serde_json::to_string_pretty(&rows)?)?;
        return Ok(());
    }
    writeln!(out, "Reliability SLOs (M165, measured locally):")?;
    for slo in slos {
        let measured = if slo.measured.is_empty() {
            "no data yet"
        } else {
            slo.measured.as_str()
        };
        writeln!(
            out,
            "  [{:^7}] {:<24} {:<44} {}",
            slo.verdict.as_str(),
            slo.id,
            slo.target,
            measured
        )?;
        if slo.verdict == crate::slo::SloVerdict::Missed {
            writeln!(out, "           remedy: {}", slo.remedy)?;
        }
    }
    Ok(())
}

/// Prints one snapshot: JSON for `--json`, a sorted table otherwise.
fn print_result(result: &MetricsGetResult, json: bool) -> Result<()> {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(result)?)?;
        return Ok(());
    }
    writeln!(out, "ContextBraid daemon metrics (M17, local registry):")?;
    writeln!(
        out,
        "  safe_mode: {} (M18 crash-loop state)",
        if result.safe_mode {
            "YES — sensing and actions are refused (E4004); run `braid doctor`"
        } else {
            "no"
        }
    )?;
    for sample in &result.metrics {
        let labels = sample
            .labels
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(",");
        let label_text = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{labels}}}")
        };
        match sample.kind.as_str() {
            "counter" | "gauge" => writeln!(
                out,
                "  {:<22}{} {} = {}",
                sample.name,
                label_text,
                sample.kind,
                sample.value.unwrap_or_default()
            )?,
            _ => writeln!(
                out,
                "  {:<22}{} count={} p50={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms",
                sample.name,
                label_text,
                sample.count.unwrap_or_default(),
                sample.p50_ms.unwrap_or_default(),
                sample.p95_ms.unwrap_or_default(),
                sample.p99_ms.unwrap_or_default(),
                sample.max_ms.unwrap_or_default()
            )?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{crash_report_ms, parse_options};

    /// Flag parsing covers the T2 surface and rejects unknown flags with the
    /// usage line (the doctor convention).
    /// M165 T1: the crash window reads each M18 report's epoch-ms stamp
    /// from its `crash-<ms>-<pid>-<hash>.log` name; anything else is not a
    /// report.
    #[test]
    fn crash_report_stamps_parse_from_file_names() {
        assert_eq!(
            crash_report_ms("crash-1700000000000-4242-ab12cd34.log"),
            Some(1_700_000_000_000)
        );
        assert_eq!(
            crash_report_ms("crash-1700000000000-4242-ab12cd34.log.part"),
            None
        );
        assert_eq!(crash_report_ms("braidd.log"), None);
    }

    #[test]
    fn options_cover_the_t2_flags() -> anyhow::Result<()> {
        let args: Vec<String> = ["--watch", "--json", "--interval", "500"]
            .iter()
            .map(|flag| (*flag).to_string())
            .collect();
        let options = parse_options(&args)?;
        assert!(options.watch && options.json && options.interval_ms == 500);
        assert!(!options.slo);
        let slo: Vec<String> = ["--slo", "--json"]
            .iter()
            .map(|flag| (*flag).to_string())
            .collect();
        assert!(
            parse_options(&slo)?.slo,
            "M165 T1: --slo narrows to the SLO table"
        );
        assert!(parse_options(&["--nope".to_string()]).is_err());
        Ok(())
    }
}
