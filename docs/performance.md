# Performance

ContextBraid's performance budgets and the numbers measured on the
M164 reference machines (M-series base, M-series Pro, Intel). A cell
within budget is the measurement; a regression is marked `✗`; a dash
is unmeasured. Targets are the ROADMAP §6 numbers.

**Status:** collecting — 3 reference machines, 0 measurements.

| Budget row | Target | M-series base (`mba-m-base`) | M-series Pro (`mbp-m-pro`) | Intel (`mbp-intel`) |
|---|---|---|---|---|
| `app_cold_launch_ms` | 500.000 | — | — | — |
| `app_footprint_mb` | 80.000 | — | — | — |
| `app_idle_cpu_percent` | 0.300 | — | — | — |
| `app_popover_open_ms` | 100.000 | — | — | — |
| `apply_10k_files_ms` | 10000.000 | — | — | — |
| `content_script_ms_per_mutation` | 1.000 | — | — | — |
| `daemon_idle_cpu_percent` | 0.300 | — | — | — |
| `daemon_rss_mb` | 60.000 | — | — | — |
| `dashboard_get_p99_ms` | 1.000 | — | — | — |
| `notification_visible_tab_p95_ms` | 300.000 | — | — | — |
| `patch_500_hunks_ms` | 2000.000 | — | — | — |
| `repo_scan_5000_dirs_warm_ms` | 300.000 | — | — | — |
| `storage_plan_1k_items_ms` | 50.000 | — | — | — |
| `stream_hash_256mb_ms` | 600.000 | — | — | — |
| `sync_tabs_ack_p99_ms` | 5.000 | — | — | — |
| `wakeups_per_second` | 1.000 | — | — | — |

## Methodology

Every number on this page is a measurement recorded in
`perf/certification.toml` (one `[[run]]` per reference machine and budget
row) and compared against the budget it names in `perf/budgets.toml`
(ROADMAP §6 targets) with the row's tolerance. The page is rendered from
those two files by `cargo run -p xtask -- perf-certify --write-page`, and
the local page gate (`cargo run -p xtask -- perf-certify --check`, run
before a release) fails when a hand-edited number ships.

1. **Reference machines.** One machine of each T1 class: M-series base
   (base Apple silicon, base RAM), M-series Pro, and Intel. The `model`
   and `os` of each machine are recorded in the ledger with its runs.
2. **Daemon latency and RSS** (`dashboard_get_p99_ms`,
   `sync_tabs_ack_p99_ms`, `daemon_rss_mb`): the release-build load
   generator, `cargo run --release -p xtask -- loadtest --clients 8 --ops
   200`, on an idle machine with the production configuration. p99 is
   taken over all client samples; RSS is the daemon's resident size after
   the run.
3. **App cold start and footprint** (`app_cold_launch_ms`, `app_footprint_mb`,
   `app_idle_cpu_percent`): the standalone app measured by
   `scripts/measure-app-metrics.sh` (`app_cold_launch_ms` is the
   `App.init` → menu-bar-startup-complete window; the footprint row is
   `vmmap` Physical footprint; idle CPU is a 20 s `ps` CPU-time delta).
4. **Long-run rows** (`daemon_idle_cpu_percent`, `wakeups_per_second`):
   the M28 soak rig's idle sampling over a 72 h run with the production
   repository and tab load (50 repos, 20 tabs).
5. **Suite benches** (`repo_scan_5000_dirs_warm_ms`,
   `stream_hash_256mb_ms`, `apply_10k_files_ms`, `patch_500_hunks_ms`,
   `storage_plan_1k_items_ms`, `content_script_ms_per_mutation`): the
   named criterion bench, release build, median of the criterion samples.
6. **Rows without an instrument** (`notification_visible_tab_p95_ms`,
   `app_popover_open_ms`): measured by hand with the step-timed
   Instruments trace — the page-state-change event to the posted
   notification (p95 over 20 turns), and the keyboard open of the menu-bar
   popover (median of 20 opens). The gate records these runs like any
   other; a procedure that can be automated later replaces step 6 without
   changing the ledger.

A dash (`—`) is a pair nobody has measured yet. The page is certified
only once every cell carries a number within budget; until then the status
line reads *collecting*.
