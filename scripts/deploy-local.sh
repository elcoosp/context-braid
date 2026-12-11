#!/usr/bin/env bash
# M30 T2 (`docs/milestones/M30.md`): the local macOS daemon deploy step,
# externalized from AGENTS.md so the copy-pasteable snippet no longer carries
# the `\$HOME` escaping that made `PLIST` resolve to the literal string
# `$HOME/…` instead of the home directory.
#
# Rebuilds the `braid` binary, swaps it into the launchd-managed app + cli
# paths, ad-hoc codesigns it (Apple Silicon Gatekeeper/AMFI otherwise
# SIGKILL on launch), and re-bootstraps the agent. Idempotent: `bootout`
# failing on a not-yet-loaded agent is expected and silenced.
#
# Run from the repo root:  `./scripts/deploy-local.sh`
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE}")/.." && pwd)"
cd "${ROOT_DIR}"

cargo build --release --package braid-cli

PLIST="$HOME/Library/LaunchAgents/com.contextbraid.daemon.plist"
APP_BIN="$HOME/Library/Application Support/ContextBraid/ContextBraid.app/Contents/MacOS/braid"
CLI_BIN="$HOME/Library/Application Support/ContextBraid/bin/braid"

launchctl bootout "gui/$(id -u)" "$PLIST" 2>/dev/null || true
cp -f target/release/braid "$APP_BIN"
cp -f target/release/braid "$CLI_BIN"
chmod +x "$APP_BIN" "$CLI_BIN"
codesign --force --sign - "$APP_BIN" "$CLI_BIN"
launchctl bootstrap "gui/$(id -u)" "$PLIST"

echo "deployed: $APP_BIN (+ $CLI_BIN), launchd agent re-bootstrapped"
