#!/usr/bin/env bash
# Measure the ContextBraid app's budget metrics against a standalone app
# process (M128 T1/A1). Unlike the hosted XCTest bundle, no test harness is
# loaded, so RSS/CPU/launch reflect the shipping process.
#
# Usage: scripts/measure-app-metrics.sh <ContextBraid.app> [out.json]
set -euo pipefail

APP="${1:?usage: scripts/measure-app-metrics.sh <ContextBraid.app> [out.json]}"
OUT="${2:-perf/last-appmetrics.json}"
RUNNER="${BRAID_METRICS_RUNNER:-macos-$(uname -m)-standalone}"
BUNDLE_ID="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Contents/Info.plist")"
EXECUTABLE="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$APP/Contents/Info.plist")"
BIN="$APP/Contents/MacOS/$EXECUTABLE"
KEY="braid.perf.launchToUsableSeconds"
MAX_LOAD="${BRAID_METRICS_MAX_LOAD:-8}"
LOAD1="$(sysctl -n vm.loadavg | awk '{print $2}')"
PID=""

if awk -v load="$LOAD1" -v limit="$MAX_LOAD" 'BEGIN { exit !(load >= limit) }'; then
  echo "measure-app-metrics: skipped — 1m load $LOAD1 >= $MAX_LOAD (wall-clock budget gate is load-sensitive; rerun on a quiet host)" >&2
  exit 75
fi

if pgrep -x "$EXECUTABLE" >/dev/null 2>&1; then
  echo "measure-app-metrics: $EXECUTABLE is already running; quit it before measuring" >&2
  exit 1
fi

cleanup() {
  if [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
    kill "$PID" 2>/dev/null || true
    for _ in $(seq 1 30); do
      kill -0 "$PID" 2>/dev/null || break
      sleep 0.1
    done
    if kill -0 "$PID" 2>/dev/null; then
      kill -9 "$PID" 2>/dev/null || true
    fi
    wait "$PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT

# Clear any previous launch record so the readback can only be this launch.
defaults delete "$BUNDLE_ID" "$KEY" >/dev/null 2>&1 || true
"$BIN" >/dev/null 2>&1 &
PID=$!

LAUNCH_SECONDS=""
for _ in $(seq 1 150); do
  LAUNCH_SECONDS="$(defaults read "$BUNDLE_ID" "$KEY" 2>/dev/null || true)"
  [ -n "$LAUNCH_SECONDS" ] && break
  kill -0 "$PID" 2>/dev/null || break
  sleep 0.1
done
if [ -z "$LAUNCH_SECONDS" ]; then
  echo "measure-app-metrics: app did not record $KEY within 15s" >&2
  exit 1
fi
if ! awk -v s="$LAUNCH_SECONDS" 'BEGIN { exit !(s ~ /^[0-9]+([.][0-9]+)?$/ && s + 0 > 0) }'; then
  echo "measure-app-metrics: invalid launch readback: $LAUNCH_SECONDS" >&2
  exit 1
fi

# Physical footprint is the per-process memory cost (Activity Monitor /
# Instruments `Phys Footprint`); `ps rss` also counts shared read-only
# framework pages and is not the app's own footprint.
footprint_mb() {
  local raw unit value
  raw="$(vmmap -summary "$1" 2>/dev/null | awk '/^Physical footprint:/ {print $3; exit}')"
  [ -n "$raw" ] || return 1
  unit="${raw: -1}"
  value="${raw%?}"
  awk -v n="$value" -v u="$unit" 'BEGIN {
    if (u == "K") n /= 1024;
    else if (u == "G") n *= 1024;
    else if (u != "M") exit 1;
    printf "%.3f", n
  }'
}

# Let the launch-time work settle, then sample idle CPU and footprint over 20s.
# `ps -o time=` has centisecond resolution, so the longer window keeps the
# idle-CPU quantization well below the 0.3% budget.
sleep 2
FOOTPRINT_MB="$(footprint_mb "$PID")"
CPU_START="$(ps -o time= -p "$PID" | tr -d ' ')"
sleep 20
FOOTPRINT_MB="$(footprint_mb "$PID")"
CPU_END="$(ps -o time= -p "$PID" | tr -d ' ')"
if [ -z "$FOOTPRINT_MB" ] || [ -z "$CPU_START" ] || [ -z "$CPU_END" ]; then
  echo "measure-app-metrics: could not sample pid $PID" >&2
  exit 1
fi

cpu_seconds() {
  awk -F: '{ if (NF == 3) printf "%.6f", $1 * 3600 + $2 * 60 + $3; else if (NF == 2) printf "%.6f", $1 * 60 + $2; else printf "%.6f", $1 }' <<<"$1"
}

CPU_DELTA="$(awk -v a="$(cpu_seconds "$CPU_START")" -v b="$(cpu_seconds "$CPU_END")" 'BEGIN { d = b - a; if (d < 0) d = 0; printf "%.6f", d }')"
LAUNCH_MS="$(awk -v s="$LAUNCH_SECONDS" 'BEGIN { printf "%.3f", s * 1000 }')"
IDLE_CPU="$(awk -v d="$CPU_DELTA" 'BEGIN { printf "%.3f", d / 20.0 * 100 }')"
if ! awk -v l="$LAUNCH_MS" -v r="$FOOTPRINT_MB" -v c="$IDLE_CPU" 'BEGIN { exit !(l >= 0 && r > 0 && c >= 0) }'; then
  echo "measure-app-metrics: non-finite or invalid metric" >&2
  exit 1
fi

mkdir -p "$(dirname "$OUT")"
cat > "$OUT" <<JSON
{
  "runner": "${RUNNER//\"/}",
  "metrics": {
    "app_cold_launch_ms": $LAUNCH_MS,
    "app_footprint_mb": $FOOTPRINT_MB,
    "app_idle_cpu_percent": $IDLE_CPU
  },
  "basis": "standalone ContextBraid.app process; launch is BraidLaunchMetrics (App.init to menu-bar startup completion); footprint is vmmap Physical footprint; idle CPU is CPU-time delta over 20s",
  "measured_by": "scripts/measure-app-metrics.sh"
}
JSON
echo "measure-app-metrics: wrote $OUT (launch ${LAUNCH_MS} ms, footprint ${FOOTPRINT_MB} MB, idle CPU ${IDLE_CPU}%, runner $RUNNER)"
