import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { renderCask, sha256File, validateVersion } from "./render-cask.mjs";

test("renderCask emits a versioned GitHub-release cask", () => {
  const cask = renderCask({
    version: "0.95.0-beta.1",
    sha256: "A".repeat(64),
  });
  assert.match(cask, /^# typed: strict\n# frozen_string_literal: true\n\ncask "context-braid" do\n/);
  assert.match(cask, /version "0\.95\.0-beta\.1"/);
  assert.match(cask, new RegExp(`sha256 "${"a".repeat(64)}"`));
  assert.match(
    cask,
    /https:\/\/github\.com\/elcoosp\/context-braid\/releases\/download\/v#\{version\}\/ContextBraid\.dmg/
  );
  assert.match(cask, /depends_on macos: ">= :sonoma"/);
  assert.match(cask, /app "ContextBraid\.app"/);
});

test("validateVersion accepts release and prerelease spellings, rejects junk", () => {
  assert.equal(validateVersion("1.0.0"), "1.0.0");
  assert.equal(validateVersion("0.95.0-beta.1"), "0.95.0-beta.1");
  assert.throws(() => validateVersion("v1.0.0"), /invalid version/);
  assert.throws(() => validateVersion("1.0"), /invalid version/);
  assert.throws(() => validateVersion("1.0.0/../../x"), /invalid version/);
});

test("sha256File hashes the DMG bytes", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cb-cask-"));
  const file = path.join(dir, "ContextBraid.dmg");
  fs.writeFileSync(file, "notarized-dmg-bytes");
  try {
    assert.equal(
      sha256File(file),
      "2e236f1291b5cb8a0d2c627b6fe9bb484a9c2a9b7b99e5e227fe85429de8eda2"
    );
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
