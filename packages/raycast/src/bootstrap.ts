import { execFile } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

export const INSTALL_BIN = path.join(
  os.homedir(),
  "Library",
  "Application Support",
  "ContextBraid",
  "bin",
  "braid",
);

const RELEASE_HOST = "https://github.com/elcoosp/context-braid";
const EXTENSION_VERSION = "0.2.0";
/**
 * M106 T2 (`docs/milestones/M106.md`): "If a bootstrap remains, verify
 * signature/checksum and version-pin to the extension." The URLs pin the
 * extension's own release tag — no floating `latest` fetch — and the
 * checksum-verified download survives only as the explicit, user-opted
 * fallback (`installEngine` tries detection first, `lib/appInstall`).
 */
export function pinnedReleaseUrls(version: string = EXTENSION_VERSION): {
  asset: string;
  sha256: string;
} {
  return {
    asset: `${RELEASE_HOST}/releases/download/v${version}/braid-macos-universal`,
    sha256: `${RELEASE_HOST}/releases/download/v${version}/braid-macos-universal.sha256`,
  };
}
const pinned = pinnedReleaseUrls();
const RELEASE_ASSET_URL = pinned.asset;
const RELEASE_SHA_URL = pinned.sha256;
/** H-010: hard cap for the streamed download. */
const MAX_BINARY_BYTES = 64 * 1024 * 1024;
const VERSION_SIDECAR = `${INSTALL_BIN}.version`;

/**
 * M0 H-009/H-010 hardening of the bootstrap download:
 * - the `.sha256` sidecar is downloaded and verified **before** anything is
 *   chmod'ed, renamed or executed;
 * - the body streams to a temp file with a size cap (no full-buffer
 *   `arrayBuffer()` of a possibly huge response);
 * - the install is atomic (tmp + rename, same directory);
 * - an installed binary whose `braid --version` no longer matches the
 *   recorded release is refreshed (H-009: upgrade when versions differ).
 */
async function downloadVerifiedBinary(dest: string): Promise<void> {
  const shaPromise = fetch(RELEASE_SHA_URL).then((r) => {
    if (!r.ok) throw new Error(`sha256 fetch failed (${r.status})`);
    return r.text();
  });
  const res = await fetch(RELEASE_ASSET_URL);
  if (!res.ok) {
    throw new Error(`Download failed (${res.status} ${res.statusText})`);
  }
  const tmpBin = `${dest}.download`;
  const stream = fs.createWriteStream(tmpBin, { mode: 0o700 });
  const body = res.body;
  if (!body) throw new Error("Download failed: empty body");
  let total = 0;
  const reader = body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > MAX_BINARY_BYTES) {
      stream.destroy();
      fs.rmSync(tmpBin, { force: true });
      throw new Error(`Download exceeds the ${MAX_BINARY_BYTES} byte cap`);
    }
    if (!stream.write(value)) {
      await new Promise<void>((resolve, reject) => {
        stream.once("drain", resolve);
        stream.once("error", reject);
      });
    }
  }
  await new Promise<void>((resolve, reject) => {
    stream.end(() => resolve());
    stream.once("error", reject);
  });

  // H-009: verify BEFORE chmod/rename/exec.
  const expected =
    (await shaPromise).trim().split(/\s+/).at(0)?.toLowerCase() ?? "";
  const actual = crypto
    .createHash("sha256")
    .update(fs.readFileSync(tmpBin))
    .digest("hex");
  if (!expected || expected !== actual) {
    fs.rmSync(tmpBin, { force: true });
    throw new Error("sha256 mismatch for the downloaded binary");
  }

  fs.chmodSync(tmpBin, 0o755);
  fs.renameSync(tmpBin, dest);
}

/** Best-effort quarantine marking on macOS (H-010). */
function markQuarantine(bin: string): void {
  if (process.platform !== "darwin") return;
  execFile(
    "xattr",
    ["-w", "com.apple.quarantine", `0081;${Date.now()};ContextBraid;`, bin],
    () => {},
  );
}

/** `braid --version` output, or null when the binary is absent/unreadable. */
export async function installedVersion(bin: string): Promise<string | null> {
  if (!fs.existsSync(bin)) return null;
  try {
    const { stdout } = await execFileAsync(bin, ["--version"]);
    return stdout.trim();
  } catch {
    return null;
  }
}

/** Whether the installed binary needs a refresh (H-009 version pinning). */
export async function needsRefresh(bin: string): Promise<boolean> {
  if (!fs.existsSync(bin)) return true;
  const ver = await installedVersion(bin);
  if (!ver) return false; // keep an existing-but-unreadable binary (offline-safe)
  try {
    const recorded = fs.readFileSync(VERSION_SIDECAR, "utf8").trim();
    return recorded.length > 0 && recorded !== ver;
  } catch {
    return false;
  }
}

export async function ensureBraidInstalledAndRunning(
  extraExtId?: string,
): Promise<void> {
  fs.mkdirSync(path.dirname(INSTALL_BIN), { recursive: true });

  if (await needsRefresh(INSTALL_BIN)) {
    await downloadVerifiedBinary(INSTALL_BIN);
    markQuarantine(INSTALL_BIN);
    const ver = await installedVersion(INSTALL_BIN);
    if (ver) fs.writeFileSync(VERSION_SIDECAR, `${ver}\n`, { mode: 0o600 });
  }

  const args = ["install"];
  if (extraExtId && extraExtId.trim().length > 0) {
    args.push(extraExtId.trim());
  }
  await execFileAsync(INSTALL_BIN, args);
}

export async function runBraidInstall(extensionId?: string): Promise<void> {
  await ensureBraidInstalledAndRunning(extensionId);
}
