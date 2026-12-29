#!/usr/bin/env bash
# scripts/usability/seed-session-state.sh — the M129 moderator's seed step
# (M129 slice 5, `docs/milestones/M129.md` T1's run leg). The protocol's
# session script (`docs/usability/protocol.md` §session script) measures
# against two start states:
#
#   T2: "Daemon seeded with 3 tabs, one needs_attention"
#   T3: "The seeded repo visible in the cockpit"
#
# This seeder provisions exactly those states through the real seams —
# `braid agent report` over the M54 ASP wire, `braid repos add` over the
# M66 pin seam — and then VERIFIES what the cockpit actually shows before
# it exits. Unlike the M54 reference helpers (`examples/asp/`, silent
# no-ops when the daemon is absent), an operator tool fails closed: a
# moderator must never run a session against a start state that is not
# real. The stable session ids make re-running the seeder idempotent (the
# same three sessions refresh; INV-14's exactly-once spirit).
#
# Usage:
#   seed-session-state.sh [--socket PATH] [--repo PATH]
#
#   --socket  the daemon socket override (defaults to the configured
#             socket, the binary's own resolution)
#   --repo    the repository to pin for T3 (default: the current
#             directory)
#
# Environment:
#   BRAID_BIN  the braid binary to drive (default: `braid` on PATH)
#
# Exit codes: 0 the start state is verified · 1 the daemon refused a step
# or the cockpit never showed the state (the braid error is on stderr) ·
# 2 a malformed invocation.

set -u

usage() {
    printf 'usage: seed-session-state.sh [--socket PATH] [--repo PATH]\n' >&2
}

die() {
    printf 'seed-session-state.sh: %s\n' "$1" >&2
    exit 1
}

SOCKET=""
REPO=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --socket)
            [ "$#" -ge 2 ] || {
                usage
                exit 2
            }
            SOCKET=$2
            shift 2
            ;;
        --repo)
            [ "$#" -ge 2 ] || {
                usage
                exit 2
            }
            REPO=$2
            shift 2
            ;;
        *)
            usage
            exit 2
            ;;
    esac
done
REPO=${REPO:-$PWD}
# The daemon pins the canonical repository path (`/private/tmp/...` on macOS
# for a `/tmp/...` input): resolve once so the verification greps the path
# the cockpit actually reports.
if [ -d "$REPO" ]; then
    REPO=$(cd "$REPO" && pwd -P)
fi
braid_bin=${BRAID_BIN:-braid}

# Every daemon-facing call rides the top-level `--socket` spelling (the
# pre-subcommand form the M129 U-004 policy keeps for scripts).
run_braid() {
    if [ -n "$SOCKET" ]; then
        "$braid_bin" --socket "$SOCKET" "$@"
    else
        "$braid_bin" "$@"
    fi
}

# One ASP report (M54): state, agent, session id, title. The location hint
# pins the session to the seeded repository (sticky per session).
report() {
    run_braid agent report \
        --state "$1" \
        --agent "$2" \
        --session "$3" \
        --repo "$REPO" \
        --title "$4" >/dev/null ||
        die "the daemon refused the $1 report for $2 — start the daemon, then re-run (the braid error is above)"
}

# T2's three tabs: two working, one needs_attention.
report working claude-code study-seed-1 "Refactoring the auth module"
report needs_attention codex-cli study-seed-2 "Needs permission to run the test suite"
report working gemini-cli study-seed-3 "Summarizing the review comments"

# T3's start state: the seeded repository visible in the cockpit.
run_braid repos add "$REPO" >/dev/null ||
    die "the daemon refused to pin $REPO — pass a trackable repository with --repo"

# Verify what the cockpit ACTUALLY shows before declaring the state ready:
# 3 sessions, exactly 1 needs-attention, the seeded repo listed. Bounded
# polling (no fixed sleeps for correctness) — the M38 machine and the
# snapshot refresh settle asynchronously.
attempt=0
while [ "$attempt" -lt 30 ]; do
    attempt=$((attempt + 1))
    roster=$(run_braid sessions --json 2>/dev/null) || {
        sleep 0.2
        continue
    }
    total=$(printf '%s' "$roster" | grep -c '"browser":' || true)
    attention=$(printf '%s' "$roster" | grep -c '"status": "needs-attention"' || true)
    if [ "$total" -eq 3 ] && [ "$attention" -eq 1 ]; then
        if run_braid repos --json 2>/dev/null | grep -Fq "$REPO"; then
            printf 'start state ready: 3 sessions (1 needs_attention), repo pinned: %s\n' "$REPO"
            exit 0
        fi
    fi
    sleep 0.2
done

die "the cockpit never showed the start state (3 sessions / 1 needs_attention) — last roster: $roster"
