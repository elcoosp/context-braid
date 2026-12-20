/**
 * M24 T4 — coverage ratchet tests (`docs/milestones/M24.md`).
 *
 * The first failing tests encode the milestone's acceptance criterion,
 * quoted for plan-fidelity:
 *
 * > **T4.** Coverage reporting (llvm-cov, c8) published as a CI artifact
 * > with a ratchet (never decreases).
 *
 * The suite drives the REAL ratchet binary (`tools/coverage_ratchet.py`)
 * over fixture lcov reports in a temp directory — never a mirror of it:
 * the legacy single-rate baseline (Rust, llvm-cov) and the labeled
 * per-surface baseline (TS, extension + raycast) must both fail below the
 * baseline, raise it on improvement, hold on equality and seed it on the
 * first run.
 */

import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";

const SCRIPT = new URL("./coverage_ratchet.py", import.meta.url).pathname;
const PYTHON = process.env.PYTHON ?? "python3";

const LCOV_50 = "LF:10\nLH:5\nend_of_record\n";
const LCOV_80 = "LF:10\nLH:8\nend_of_record\n";

function run(args, cwd) {
  return spawnSync(PYTHON, [SCRIPT, ...args], {
    cwd,
    encoding: "utf8",
  });
}

function scratch() {
  return mkdtempSync(join(tmpdir(), "ratchet-test-"));
}

function write(path, text) {
  writeFileSync(path, text);
  return path;
}

test("rust mode: below the baseline fails the run (never decreases)", () => {
  const dir = scratch();
  const lcov = write(join(dir, "cov.lcov"), LCOV_50);
  const baseline = write(join(dir, "baseline.txt"), "0.8000\n");
  const res = run([lcov, "--baseline", baseline], dir);
  assert.notEqual(res.status, 0, `expected failure, got: ${res.stderr}`);
  assert.match(res.stderr, /below the/);
  assert.match(res.stderr, /never decreases/);
});

test("rust mode: a raise rewrites the baseline upward", () => {
  const dir = scratch();
  const lcov = write(join(dir, "cov.lcov"), LCOV_80);
  const baseline = write(join(dir, "baseline.txt"), "0.5000\n");
  const res = run([lcov, "--baseline", baseline], dir);
  assert.equal(res.status, 0, res.stderr);
  assert.match(readFileSync(baseline, "utf8"), /^0\.8000\n$/);
  assert.match(res.stdout, /baseline raised/);
});

test("rust mode: equal rate holds the ratchet", () => {
  const dir = scratch();
  const lcov = write(join(dir, "cov.lcov"), LCOV_50);
  const baseline = write(join(dir, "baseline.txt"), "0.5000\n");
  const res = run([lcov, "--baseline", baseline], dir);
  assert.equal(res.status, 0, res.stderr);
  assert.match(res.stdout, /ratchet holds/);
  assert.equal(readFileSync(baseline, "utf8"), "0.5000\n");
});

test("rust mode: missing baseline seeds it (M24 T4 first run)", () => {
  const dir = scratch();
  const lcov = write(join(dir, "cov.lcov"), LCOV_50);
  const baseline = join(dir, "baseline.txt");
  const res = run([lcov, "--baseline", baseline], dir);
  assert.equal(res.status, 0, res.stderr);
  assert.match(res.stdout, /baseline seeded/);
  assert.equal(readFileSync(baseline, "utf8"), "0.5000\n");
});

test("labeled mode: per-surface rates live on shared baseline lines", () => {
  const dir = scratch();
  const lcov = write(join(dir, "ext.lcov"), LCOV_80);
  const baseline = write(join(dir, "ts-baseline.txt"), "extension 0.9000\nraycast 0.9000\n");
  const res = run([lcov, "--baseline", baseline, "--label", "extension"], dir);
  assert.notEqual(res.status, 0, "extension at 80% must fail a 90% baseline");
  assert.match(res.stderr, /extension/);
  // the sibling label's line must be untouched
  assert.match(readFileSync(baseline, "utf8"), /^raycast 0\.9000$/m);
});

test("labeled mode: a raise rewrites only that label's line", () => {
  const dir = scratch();
  const lcov = write(join(dir, "ext.lcov"), LCOV_80);
  const baseline = write(join(dir, "ts-baseline.txt"), "extension 0.5000\nraycast 0.9000\n");
  const res = run([lcov, "--baseline", baseline, "--label", "extension"], dir);
  assert.equal(res.status, 0, res.stderr);
  const lines = readFileSync(baseline, "utf8").split("\n");
  assert.deepEqual(lines, ["extension 0.8000", "raycast 0.9000", ""]);
});

test("labeled mode: missing label on an existing file appends it", () => {
  const dir = scratch();
  const lcov = write(join(dir, "ray.lcov"), LCOV_50);
  const baseline = write(join(dir, "ts-baseline.txt"), "extension 0.9000\n");
  const res = run([lcov, "--baseline", baseline, "--label", "raycast"], dir);
  assert.equal(res.status, 0, res.stderr);
  assert.match(res.stdout, /raycast/);
  assert.match(readFileSync(baseline, "utf8"), /^raycast 0\.5000$/m);
});

test("labeled mode: missing baseline file seeds just that label", () => {
  const dir = scratch();
  const lcov = write(join(dir, "ray.lcov"), LCOV_50);
  const baseline = join(dir, "ts-baseline.txt");
  const res = run([lcov, "--baseline", baseline, "--label", "raycast"], dir);
  assert.equal(res.status, 0, res.stderr);
  assert.match(res.stdout, /baseline seeded/);
  assert.equal(readFileSync(baseline, "utf8"), "raycast 0.5000\n");
});

test("a report with no coverage records is rejected", () => {
  const dir = scratch();
  const lcov = write(join(dir, "broken.lcov"), "not an lcov file\n");
  const res = run([lcov, "--baseline", join(dir, "baseline.txt")], dir);
  assert.notEqual(res.status, 0);
  assert.match(res.stderr, /no coverage records/);
});

test("the committed ratchet baselines exist and parse (CI cannot ratchet without them)", () => {
  // The runner-facing ratchet only engages when the baseline is committed:
  // a seeded-then-forgotten file makes every run re-seed, i.e. never ratchet.
  const repo = new URL("../", import.meta.url).pathname;
  assert.equal(existsSync(join(repo, "docs", "coverage-baseline.txt")), true);
  assert.equal(existsSync(join(repo, "docs", "ts-coverage-baseline.txt")), true);
  const ts = readFileSync(join(repo, "docs", "ts-coverage-baseline.txt"), "utf8");
  assert.match(ts, /^extension 0\.\d{4}$/m);
  assert.match(ts, /^raycast 0\.\d{4}$/m);
});
