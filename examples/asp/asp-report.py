#!/usr/bin/env python3
"""examples/asp/asp-report.py — the published Agent Status Protocol
reference helper (M54 T1/T2, ``docs/asp.md`` §6): the Python twin of
``asp-report.sh``, standard library only — no dependencies. It speaks
protocol v2 natively over the daemon's Unix socket (the mandatory
``session.open`` handshake, then one ``asp.report`` request), so a Python
tool embeds agent reporting without shelling out.

Usage::

    asp-report.py <state> <agent> <session-id> [repo] [title]

    state     working | needs_attention | completed | idle
    agent     reporter identity, e.g. claude-code
    session   stable session id the reporter owns
    repo      absolute repository path hint (optional; sticky per session)
    title     human title shown in the cockpit (optional)

Contract (``docs/asp.md`` §6): a helper is a NO-OP when the daemon is
absent — exit 0, silent, on the coded daemon-unreachable error (E1005).
A malformed invocation exits 2 before touching the socket; any other
daemon refusal surfaces on stderr with exit 1.

Socket resolution (documented order):
  1. ``CONTEXT_BRAID_RUN_DIR``/braid.sock (the scripts' override)
  2. the config file's ``daemon.socket_path`` when that file parses
     (``CONTEXT_BRAID_CONFIG_FILE`` or the platform default; TOML via
     ``tomllib``)
  3. the platform data dir's ``ContextBraid/run/braid.sock``
"""

from __future__ import annotations

import json
import os
import socket
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11 lacks the stdlib TOML parser
    tomllib = None  # type: ignore[assignment]

STATES = ("working", "needs_attention", "completed", "idle")
REQUEST_TIMEOUT = 5.0

usage_text = (
    "usage: asp-report.py <state> <agent> <session-id> [repo] [title]\n"
    "       state: working | needs_attention | completed | idle\n"
)


def fail_usage(message: str) -> None:
    print(f"asp-report.py: {message}", file=sys.stderr)
    print(usage_text, file=sys.stderr, end="")
    sys.exit(2)


def platform_data_dir() -> Path:
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support"
    return Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local" / "share")


def resolve_socket() -> Path:
    run_dir = os.environ.get("CONTEXT_BRAID_RUN_DIR", "").strip()
    if run_dir:
        return Path(run_dir) / "braid.sock"
    config_file = os.environ.get("CONTEXT_BRAID_CONFIG_FILE", "").strip()
    if not config_file:
        config_file = str(Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "contextbraid" / "config.toml")
    path = Path(config_file)
    if path.is_file():
        configured = configured_socket_path(path)
        if configured.strip():
            return Path(configured)
    return platform_data_dir() / "ContextBraid" / "run" / "braid.sock"


def configured_socket_path(path: Path) -> str:
    """Reads `daemon.socket_path` from the config; "" on any failure."""
    if tomllib is not None:
        try:
            with path.open("rb") as handle:
                document = tomllib.load(handle)
            return str(document.get("daemon", {}).get("socket_path", ""))
        except (OSError, tomllib.TOMLDecodeError):
            return ""  # a broken config falls through to the platform default
    try:
        text = path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""
    section = ""
    for raw_line in text.splitlines():
        line = raw_line.split("#", 1)[0].strip()
        if line.startswith("[") and line.endswith("]"):
            section = line.strip("[]").strip()
        elif section == "daemon" and "=" in line:
            key, value = line.split("=", 1)
            if key.strip() == "socket_path":
                return value.strip().strip('"').strip("'")
    return ""


def exchange(socket_path: Path, request: dict[str, object]) -> dict[str, object]:
    """One connect → handshake → request round trip; returns the reply."""
    connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    connection.settimeout(REQUEST_TIMEOUT)
    connection.connect(str(socket_path))
    try:
        with connection.makefile("rwb") as wire:
            wire.write(
                json.dumps(
                    {
                        "v": 2,
                        "id": "asp-report-open",
                        "kind": "request",
                        "method": "session.open",
                        "params": {"role": "cli", "accept": ["v2"]},
                    }
                ).encode()
                + b"\n"
            )
            wire.flush()
            reply = read_reply(wire, "asp-report-open")
            if reply.get("kind") == "error":
                print(describe_error(reply), file=sys.stderr)
                sys.exit(1)
            capabilities = reply.get("result") or {}
            if capabilities.get("protocol") != "v2":
                print(
                    f"asp-report.py: the daemon negotiated {capabilities.get('protocol')!r}, not v2",
                    file=sys.stderr,
                )
                sys.exit(1)
            wire.write(
                json.dumps(
                    {
                        "v": 2,
                        "id": "asp-report-1",
                        "kind": "request",
                        "method": "asp.report",
                        "params": request,
                    }
                ).encode()
                + b"\n"
            )
            wire.flush()
            return read_reply(wire, "asp-report-1")
    finally:
        connection.close()


def read_reply(wire, request_id: str) -> dict[str, object]:
    """Reads lines until the reply with the request's id arrives (events
    interleaved on the wire are skipped)."""
    while True:
        line = wire.readline()
        if not line:
            raise ConnectionError("the daemon closed the connection")
        envelope = json.loads(line.decode())
        if envelope.get("id") == request_id:
            return envelope


def describe_error(reply: dict[str, object]) -> str:
    error = reply.get("error") or {}
    code = error.get("code", "?")
    message = error.get("message", "the daemon refused the report")
    return f"asp-report.py: E{code} {message}"


def main() -> None:
    argv = sys.argv[1:]
    if len(argv) < 3 or len(argv) > 5:
        fail_usage("expected 3–5 arguments")
    state, agent, session = argv[0], argv[1], argv[2]
    repo = argv[3] if len(argv) > 3 else ""
    title = argv[4] if len(argv) > 4 else ""
    if state not in STATES:
        fail_usage(f"unknown state {state!r} (working | needs_attention | completed | idle)")

    request: dict[str, object] = {
        "state": state,
        "agent": agent,
        "session_id": session,
    }
    if repo:
        request["repo"] = repo
    if title:
        request["title"] = title

    socket_path = resolve_socket()
    try:
        reply = exchange(socket_path, request)
    except (FileNotFoundError, ConnectionRefusedError):
        # E1005's class — the daemon socket is absent or nothing is
        # listening: the no-op contract (scripts and hooks never break
        # outside a cockpit). A hung socket or any other socket error is
        # a real failure and surfaces below.
        sys.exit(0)
    except Exception as err:  # noqa: BLE001 — a script's clean top line
        print(f"asp-report.py: {err}", file=sys.stderr)
        sys.exit(1)
    if reply.get("kind") == "error":
        print(describe_error(reply), file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
