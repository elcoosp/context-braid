#!/usr/bin/env node
// examples/asp/asp-report.js — the published Agent Status Protocol
// reference helper (M54 T1/T2, `docs/asp.md` §6): the Node twin of
// `asp-report.sh`, standard library only — no dependencies. It speaks
// protocol v2 natively over the daemon's Unix socket (the mandatory
// `session.open` handshake, then one `asp.report` request), so a Node
// tool embeds agent reporting without shelling out.
//
// Usage:
//   asp-report.js <state> <agent> <session-id> [repo] [title]
//
//   state     working | needs_attention | completed | idle
//   agent     reporter identity, e.g. claude-code
//   session   stable session id the reporter owns
//   repo      absolute repository path hint (optional; sticky per session)
//   title     human title shown in the cockpit (optional)
//
// Contract (`docs/asp.md` §6): a helper is a NO-OP when the daemon is
// absent — exit 0, silent, on the coded daemon-unreachable error (E1005).
// A malformed invocation exits 2 before touching the socket; any other
// daemon refusal surfaces on stderr with exit 1.
//
// Socket resolution (documented order):
//   1. CONTEXT_BRAID_RUN_DIR/braid.sock (the scripts' override)
//   2. the platform data dir's ContextBraid/run/braid.sock
// Config-file socket overrides ride the shell helper or the binary (the
// Node standard library has no TOML parser; this helper keeps to stdlib).

"use strict";

const net = require("node:net");
const os = require("node:os");
const path = require("node:path");

const STATES = new Set(["working", "needs_attention", "completed", "idle"]);
const REQUEST_TIMEOUT_MS = 5000;

function failUsage(message) {
  process.stderr.write(`asp-report.js: ${message}\n`);
  process.stderr.write(
    "usage: asp-report.js <state> <agent> <session-id> [repo] [title]\n" +
      "       state: working | needs_attention | completed | idle\n",
  );
  process.exit(2);
}

function platformDataDir() {
  if (process.platform === "darwin") {
    return path.join(os.homedir(), "Library", "Application Support");
  }
  return process.env.XDG_DATA_HOME || path.join(os.homedir(), ".local", "share");
}

function resolveSocket() {
  const runDir = (process.env.CONTEXT_BRAID_RUN_DIR || "").trim();
  if (runDir) {
    return path.join(runDir, "braid.sock");
  }
  return path.join(platformDataDir(), "ContextBraid", "run", "braid.sock");
}

function describeError(reply) {
  const error = reply.error || {};
  return `asp-report.js: E${error.code ?? "?"} ${error.message ?? "the daemon refused the report"}`;
}

// One connect → handshake → request round trip; resolves with the reply
// envelope of the asp.report request.
function exchange(socketPath, request) {
  return new Promise((resolve, reject) => {
    const wire = net.createConnection({ path: socketPath });
    let buffer = "";
    const pending = new Map([
      ["asp-report-open", null],
      ["asp-report-1", null],
    ]);
    const timer = setTimeout(() => {
      wire.destroy();
      reject(new Error("the daemon did not answer within 5 s"));
    }, REQUEST_TIMEOUT_MS);

    const fail = (error) => {
      clearTimeout(timer);
      wire.destroy();
      reject(error);
    };
    wire.on("error", fail);

    wire.on("connect", () => {
      writeRequest(wire, "asp-report-open", "session.open", {
        role: "cli",
        accept: ["v2"],
      });
    });

    wire.on("data", (chunk) => {
      buffer += chunk.toString("utf8");
      let newline = buffer.indexOf("\n");
      while (newline !== -1) {
        const line = buffer.slice(0, newline).trim();
        buffer = buffer.slice(newline + 1);
        newline = buffer.indexOf("\n");
        if (!line) {
          continue;
        }
        let envelope;
        try {
          envelope = JSON.parse(line);
        } catch {
          fail(new Error("the daemon sent a malformed envelope"));
          return;
        }
        if (pending.has(envelope.id)) {
          pending.set(envelope.id, envelope);
        }
        const handshake = pending.get("asp-report-open");
        if (handshake && !pending.get("asp-report-1")) {
          if (handshake.kind === "error") {
            fail(new Error(describeError(handshake)));
            return;
          }
          if (handshake.result?.protocol !== "v2") {
            fail(
              new Error(
                `the daemon negotiated ${handshake.result?.protocol}, not v2`,
              ),
            );
            return;
          }
          writeRequest(wire, "asp-report-1", "asp.report", request);
        }
        const reply = pending.get("asp-report-1");
        if (reply) {
          clearTimeout(timer);
          wire.end();
          resolve(reply);
          return;
        }
      }
    });
  });
}

function writeRequest(wire, id, method, params) {
  wire.write(
    `${JSON.stringify({
      v: 2,
      id,
      kind: "request",
      method,
      params,
    })}\n`,
  );
}

function main() {
  const argv = process.argv.slice(2);
  if (argv.length < 3 || argv.length > 5) {
    failUsage("expected 3–5 arguments");
  }
  const [state, agent, session, repo, title] = argv;
  if (!STATES.has(state)) {
    failUsage(
      `unknown state '${state}' (working | needs_attention | completed | idle)`,
    );
  }
  const request = { state, agent, session_id: session };
  if (repo) {
    request.repo = repo;
  }
  if (title) {
    request.title = title;
  }

  exchange(resolveSocket(), request)
    .then((reply) => {
      if (reply.kind === "error") {
        process.stderr.write(`${describeError(reply)}\n`);
        process.exit(1);
      }
    })
    .catch((error) => {
      // E1005's class — the daemon socket is unreachable: the no-op
      // contract (scripts and hooks never break outside a cockpit).
      if (["ECONNREFUSED", "ENOENT", "EACCES", "ETIMEDOUT"].includes(error.code)) {
        process.exit(0);
      }
      if (error.message === "the daemon did not answer within 5 s") {
        // A hung daemon is a real failure, not an absent one.
        process.stderr.write(`asp-report.js: ${error.message}\n`);
        process.exit(1);
      }
      process.stderr.write(`asp-report.js: ${error.message}\n`);
      process.exit(1);
    });
}

main();
