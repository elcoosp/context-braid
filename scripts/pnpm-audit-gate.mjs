#!/usr/bin/env node
// M4 T2/A1 — `pnpm audit --prod` gate with an expiry-dated allow-list.
//
// Fails (exit 1) when:
//   - a production dependency has an advisory that is not covered by an
//     entry in `docs/security/npm-audit-allowlist.json`, or
//   - a covering entry has expired (`expires` < today, UTC) — expired
//     entries must be re-reviewed or fixed, never ignored silently.
//
// Warns (still exit 0) when an allow-list entry no longer matches any
// advisory, so stale entries get pruned in review.
//
// Allow-list format and the review process are documented in
// docs/security/dependency-policy.md (M4 A3).

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const ROOT = path.resolve(import.meta.dirname, "..");
const ALLOWLIST_PATH = path.join(ROOT, "docs/security/npm-audit-allowlist.json");

function loadAllowlist() {
  let raw;
  try {
    raw = fs.readFileSync(ALLOWLIST_PATH, "utf8");
  } catch {
    console.error(`✗ allow-list missing: ${ALLOWLIST_PATH}`);
    process.exit(2);
  }
  const parsed = JSON.parse(raw);
  if (!parsed || !Array.isArray(parsed.entries)) {
    console.error("✗ allow-list must be `{ \"entries\": [...] }`");
    process.exit(2);
  }
  for (const entry of parsed.entries) {
    for (const key of ["id", "package", "reason", "expires"]) {
      if (typeof entry[key] !== "string" || entry[key].length === 0) {
        console.error(`✗ allow-list entry missing string field "${key}": ${JSON.stringify(entry)}`);
        process.exit(2);
      }
    }
    if (!/^\d{4}-\d{2}-\d{2}$/.test(entry.expires)) {
      console.error(`✗ allow-list entry "expires" must be YYYY-MM-DD: ${JSON.stringify(entry)}`);
      process.exit(2);
    }
  }
  return parsed.entries;
}

function runAudit() {
  try {
    const out = execFileSync("pnpm", ["audit", "--prod", "--json"], {
      cwd: ROOT,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
    return JSON.parse(out);
  } catch (err) {
    // pnpm audit exits non-zero when advisories exist; stdout still has JSON.
    const stdout = typeof err.stdout === "string" ? err.stdout : "";
    if (stdout.trim().startsWith("{")) {
      return JSON.parse(stdout);
    }
    console.error(`✗ pnpm audit failed to run: ${err.message}`);
    process.exit(2);
  }
}

function main() {
  const today = new Date().toISOString().slice(0, 10);
  const allowlist = loadAllowlist();
  const report = runAudit();
  const advisories = Object.values(report.advisories ?? {});

  const failures = [];
  for (const entry of allowlist) {
    if (entry.expires < today) {
      failures.push(
        `allow-list entry expired ${entry.expires}: ${entry.id} (${entry.package}) — ${entry.reason}`,
      );
    }
  }

  const covered = new Set();
  for (const advisory of advisories) {
    const entry = allowlist.find(
      (e) => e.id === advisory.id || (advisory.id === undefined && e.package === advisory.module_name),
    );
    if (!entry) {
      failures.push(
        `unallowlisted prod advisory: ${advisory.id ?? "?"} ${advisory.module_name} ` +
          `[${advisory.severity}] ${advisory.title} — fixed in ${advisory.patched_versions}`,
      );
    } else {
      covered.add(entry.id);
    }
  }

  const stale = allowlist.filter((e) => !covered.has(e.id) && e.expires >= today);
  for (const entry of stale) {
    console.warn(`⚠ allow-list entry matches no current advisory (prune at review): ${entry.id}`);
  }

  if (failures.length > 0) {
    console.error(`✗ pnpm audit gate failed (${failures.length}):`);
    for (const failure of failures) {
      console.error(`  - ${failure}`);
    }
    console.error("  see docs/security/dependency-policy.md for the allow-list process");
    process.exit(1);
  }

  console.log(
    `pnpm audit gate ok: ${advisories.length} prod advisory(ies), ` +
      `${allowlist.length} allow-list entr(ies), no expiries`,
  );
}

main();
