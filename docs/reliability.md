# Reliability SLOs and self-healing

M165 (`milestones/M165.md`) defines the reliability objectives ContextBraid
measures locally and the repairs `braid doctor --fix` applies on its own.
Nothing here leaves the machine: the numbers come from the daemon's in-process
metrics registry (M17) and its crash-report directory (M18), read over the
private socket by `braid stats` (INV-08, zero telemetry).

## The objectives

| id | target | how it is measured |
|---|---|---|
| `crash_free_days` | ≥ 99.9 % of days crash-free (30-day window) | distinct UTC days in the trailing 30 on which an M18 crash report was written |
| `focus_success` | ≥ 99 % of `tab.focus` outcomes succeed | the platform's answer to each focus (a stale tab's `E4006` is a failure) |
| `notify_delivery_success` | ≥ 99.5 % of notifications delivered | alerts that reached the app channel or the helper over every alert that reached the delivery tail |
| `reconnect_p95_ms` | p95 < 3000 ms | a persistent client's (app, extension, Raycast) re-handshake timed from the instant its subscribed connection dropped |

Rates fold over the counters the daemon has accumulated since it started; the
crash window folds the persisted reports, so it survives restarts. An
objective with no observations yet reports `no_data` — never a flattering
pass (INV-15).

## Reading them

```bash
braid stats              # the M17 metrics table, then the SLO table
braid stats --slo        # the SLO table alone
braid stats --slo --json # the fold, machine-readable
```

A missed objective prints the doctor check that owns its remedy, for example:

```
Reliability SLOs (M165, measured locally):
  [  met  ] crash_free_days          >= 99.9 % of days crash-free (30-day window) 100.0 % (0 crash day(s) in the last 30)
  [missed ] focus_success            >= 99 % of tab.focus outcomes succeed        50.0 % (1/2 focus outcomes)
           remedy: braid doctor (tcc.accessibility)
  [no_data] notify_delivery_success  >= 99.5 % of notifications delivered         no data yet
  [  met  ] reconnect_p95_ms         p95 < 3000 ms                                p95 128 ms (1 reconnect(s))
```

## Self-healing

`braid doctor --fix` applies the repairs that are safe to run unattended and
logs every one it applied (`repaired <check> — <detail>`) on stdout and in the
rotating daemon log, so a fix is never indistinguishable from a no-op. The
repairs are idempotent: a second `--fix` changes nothing and reports nothing.

| repair | what `--fix` does |
|---|---|
| private run directory (the socket's parent) missing or world-readable | recreates it at 0700, or restores the mode (INV-10) |
| log directory or log files too permissive | restores 0700 on the directory and 0600 on each file |
| native-messaging manifests stale or missing | regenerates them from the approval ledger against the current host link (M47) |

A recreated run directory does not bring the listening socket back: the daemon
must restart to re-bind it (launchd's `KeepAlive` does this on macOS), and the
doctor's `daemon.alive` check names that remedy.

The chaos rig (`cargo run -p xtask -- chaos`) exercises the run-directory
repair alongside the M28 fault scenarios and runs nightly in the `nightly-soak` workflow.
