#!/usr/bin/env bash
# examples/asp/asp-report.sh — the published Agent Status Protocol
# reference helper (M54 T1/T2, `docs/asp.md` §6): the five-line script the
# M54 A1 acceptance cites, and the reporter shape the M129 moderator kit
# documents. Speaks to the daemon through the shipped `braid` binary's
# `agent report` surface, so the wire, the rate limits and the peer-uid
# auth stay the daemon's own.
#
# Usage:
#   asp-report.sh <state> <agent> <session-id> [repo] [title]
#
#   state     working | needs_attention | completed | idle  (the ASP v1
#             grammar; `needs-attention` is accepted as an alias)
#   agent     reporter identity, e.g. claude-code
#   session   stable session id the reporter owns; repeated reports
#             refresh the same session
#   repo      absolute repository path hint (optional; sticky per session)
#   title     human title shown in the cockpit and notifications (optional)
#
# Contract (docs/asp.md §6): a helper is a NO-OP when the daemon is
# absent — scripts and hooks never break outside a running cockpit. Only
# the coded daemon-unreachable error (E1005) is swallowed; a refused
# report or another daemon answer surfaces on stderr with exit 1, and a
# malformed invocation exits 2 before touching the daemon.
#
# Environment:
#   BRAID_BIN  the braid binary to drive (default: `braid` on PATH)
#   CONTEXT_BRAID_RUN_DIR / CONTEXT_BRAID_CONFIG_FILE  pass through to
#              the binary's socket resolution unchanged

set -u

usage() {
    printf 'usage: asp-report.sh <state> <agent> <session-id> [repo] [title]\n' >&2
    printf '       state: working | needs_attention | completed | idle\n' >&2
}

if [ "$#" -lt 3 ] || [ "$#" -gt 5 ]; then
    usage
    exit 2
fi

state=$1
agent=$2
session=$3
repo=${4:-}
title=${5:-}

case "$state" in
    working | needs_attention | needs-attention | completed | idle) ;;
    *)
        printf 'asp-report.sh: unknown state '"'"'%s'"'"' (working | needs_attention | completed | idle)\n' "$state" >&2
        exit 2
        ;;
esac

braid_bin=${BRAID_BIN:-braid}

args=(agent report --state "$state" --agent "$agent" --session "$session")
[ -n "$repo" ] && args+=(--repo "$repo")
[ -n "$title" ] && args+=(--title "$title")

if ! answer=$("$braid_bin" "${args[@]}" 2>&1); then
    case "$answer" in
        # E1005 — Daemon socket unavailable: the no-op contract (hooks and
        # scripts keep working outside a running cockpit).
        *E1005*) exit 0 ;;
        *)
            printf '%s\n' "$answer" >&2
            exit 1
            ;;
    esac
fi
