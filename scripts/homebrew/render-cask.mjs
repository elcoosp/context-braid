#!/usr/bin/env node
/**
 * Render the Homebrew cask for a published ContextBraid DMG (M167).
 *
 * The release workflow uploads the notarized `ContextBraid.dmg` asset; after
 * a release is published, run this script with the DMG to compute its
 * sha256 and emit a publishable cask file. This is a packaging helper: it
 * does not publish the cask to Homebrew.
 *
 * Usage:
 *   node scripts/homebrew/render-cask.mjs --version 0.95.0-beta.1 --dmg dist/ContextBraid.dmg [--out packaging/homebrew/context-braid.rb]
 */

import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

export const RELEASE_ASSET = "ContextBraid.dmg";
const VERSION_PATTERN = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?$/;
const SHA256_PATTERN = /^[0-9a-f]{64}$/i;

/** Validate a SemVer-ish release version, allowing a prerelease suffix. */
export function validateVersion(version) {
  if (typeof version !== "string" || !VERSION_PATTERN.test(version)) {
    throw new Error(`invalid version: ${version}`);
  }
  return version;
}

/** Return the cask text for a version and its DMG sha256. */
export function renderCask({ version, sha256 }) {
  validateVersion(version);
  if (typeof sha256 !== "string" || !SHA256_PATTERN.test(sha256)) {
    throw new Error("sha256 must be a 64-character hex digest");
  }
  return `# typed: strict
# frozen_string_literal: true

cask "context-braid" do
  version "${version}"
  sha256 "${sha256.toLowerCase()}"

  url "https://github.com/elcoosp/context-braid/releases/download/v#{version}/${RELEASE_ASSET}"
  name "ContextBraid"
  desc "Menu bar cockpit for local Git repositories and AI agent sessions"
  homepage "https://github.com/elcoosp/context-braid"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: ">= :sonoma"

  app "ContextBraid.app"
end
`;
}

/** Compute the sha256 of a file. */
export function sha256File(filePath) {
  const hash = createHash("sha256");
  hash.update(fs.readFileSync(filePath));
  return hash.digest("hex");
}

function parseArgs(argv) {
  const flags = {};
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--version" || arg === "--dmg" || arg === "--out") {
      const value = argv[i + 1];
      if (!value) {
        throw new Error(`${arg} needs a value`);
      }
      flags[arg.slice(2)] = value;
      i += 1;
    } else if (arg === "--help" || arg === "-h") {
      flags.help = true;
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return flags;
}

function main() {
  let flags;
  try {
    flags = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(`render-cask: ${error.message}`);
    process.exit(2);
  }
  if (flags.help) {
    console.log(
      "usage: node scripts/homebrew/render-cask.mjs --version <version> --dmg <ContextBraid.dmg> [--out <file>]"
    );
    return;
  }
  if (!flags.version || !flags.dmg) {
    console.error(
      "render-cask: --version and --dmg are required (use --help for usage)"
    );
    process.exit(2);
  }
  const dmgPath = path.resolve(flags.dmg);
  if (!fs.existsSync(dmgPath) || !fs.statSync(dmgPath).isFile()) {
    console.error(`render-cask: DMG not found: ${dmgPath}`);
    process.exit(1);
  }
  let cask;
  try {
    cask = renderCask({
      version: flags.version,
      sha256: sha256File(dmgPath),
    });
  } catch (error) {
    console.error(`render-cask: ${error.message}`);
    process.exit(1);
  }
  if (flags.out) {
    const outPath = path.resolve(flags.out);
    fs.mkdirSync(path.dirname(outPath), { recursive: true });
    fs.writeFileSync(outPath, cask);
    console.log(`render-cask: wrote ${outPath}`);
  } else {
    process.stdout.write(cask);
  }
}

if (
  process.argv[1] &&
  fs.realpathSync(path.resolve(process.argv[1])) ===
    fs.realpathSync(fileURLToPath(import.meta.url))
) {
  main();
}
