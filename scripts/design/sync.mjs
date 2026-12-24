#!/usr/bin/env node
/**
 * M123 — the design-token sync writer (`docs/milestones/M123.md` T2/A1).
 *
 * Reads `design/tokens.json`, renders the two generated constants files
 * and writes them:
 *
 *   - packages/swift-client/Sources/BraidDesign/GeneratedTokens.swift
 *   - packages/raycast/src/designTokens.gen.ts
 *
 * `--check` regenerates into memory instead and exits 1 when the committed
 * outputs differ (the CI drift gate, like `xtask codegen --check`);
 * `--root <dir>` redirects the repo root for tests. Run:
 * `pnpm run design:sync` (write) / `pnpm run design:sync -- --check`.
 */

import fs from "node:fs";
import path from "node:path";
import { loadTokens, renderSwiftTokens, renderTsTokens } from "./lib.mjs";

const args = process.argv.slice(2);
const check = args.includes("--check");
const rootIndex = args.indexOf("--root");
const ROOT = rootIndex >= 0
  ? path.resolve(args[rootIndex + 1])
  : path.resolve(import.meta.dirname, "..", "..");

const OUTPUTS = [
  { rel: "packages/swift-client/Sources/BraidDesign/GeneratedTokens.swift", render: renderSwiftTokens },
  { rel: "packages/raycast/src/designTokens.gen.ts", render: renderTsTokens },
];

const tokens = loadTokens(path.join(ROOT, "design", "tokens.json"));

let drifted = false;
for (const { rel, render } of OUTPUTS) {
  const content = render(tokens);
  const target = path.join(ROOT, rel);
  if (check) {
    const current = fs.readFileSync(target, "utf8");
    if (current !== content) {
      console.error(`design tokens out of date: ${rel} (run \`pnpm run design:sync\`)`);
      drifted = true;
    }
  } else {
    fs.writeFileSync(target, content);
    console.log(`wrote ${rel} (${content.length} bytes)`);
  }
}

if (drifted) process.exit(1);
