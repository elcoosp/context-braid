import { execFile } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { detectBraidInstall } from "./lib/appInstall";
import type { BraidInstall } from "./lib/appInstall";
import {
  assertManifestPinsArtifact,
  sha256Hex,
  verifyManifestSignature,
} from "./lib/updateManifest";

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
/**
 * The release version the manifest, signature and artifact are pinned to
 * (M106 T2 / M22 T4). `packages/raycast/package.json` deliberately carries
 * no `version` field (the M32 version-parity set excludes Raycast), so the
 * pin is this constant and must move with the release train — the previous
 * 0.2.0 constant predated v0.5.0-beta.1 and would have made the T4 version
 * check reject every fresh release. `release.yml` derives the manifest's
 * version from the pushed tag; the two must correspond (M31 release train).
 */
const EXTENSION_VERSION = "0.5.0-beta.1";
/**
 * M106 T2 (`docs/milestones/M106.md`): "If a bootstrap remains, verify
 * signature/checksum and version-pin to the extension." The URLs pin the
 * extension's own release tag — no floating `latest` fetch — and the
 * checksum-verified download survives only as the explicit, user-opted
 * fallback (`installEngine` tries detection first, `lib/appInstall`).
 *
 * M22 T4 (`docs/milestones/M22.md`): "Raycast bootstrap verifies the
 * artifact against the signed manifest or defers to the app's updater."
 * The manifest URLs pin the EdDSA-signed release manifest and its detached
 * signature to the same tag; the download path verifies the signature and
 * the manifest's artifact digest before anything is chmod'ed, renamed or
 * executed (`lib/updateManifest`, vectors: `packages/testkit/src/vectors/
 * update-manifest/`).
 */
export function pinnedReleaseUrls(version: string = EXTENSION_VERSION): {
  asset: string;
  sha256: string;
  manifest: string;
  manifestSig: string;
} {
  return {
    asset: `${RELEASE_HOST}/releases/download/v${version}/braid-macos-universal`,
    sha256: `${RELEASE_HOST}/releases/download/v${version}/braid-macos-universal.sha256`,
    manifest: `${RELEASE_HOST}/releases/download/v${version}/braid-update-manifest.json`,
    manifestSig: `${RELEASE_HOST}/releases/download/v${version}/braid-update-manifest.json.sig`,
  };
}
/** H-010: hard cap for the streamed download. */
const MAX_BINARY_BYTES = 64 * 1024 * 1024;
const VERSION_SIDECAR = `${INSTALL_BIN}.version`;

/** Injectable transport for the manifest-verified download (M24: fakes). */
export interface DownloadOptions {
  /** Fetch replacement serving the pinned URLs (tests). */
  fetchImpl?: (url: string) => Response | Promise<Response>;
  /**
   * The version the bootstrap must stay pinned to (defaults to the
   * extension's own release tag, M106 T2).
   */
  pinnedVersion?: string;
  /**
   * The verifying key for the manifest signature (defaults to the
   * embedded release key; tests inject the shared fixture key).
   */
  publicKeyHex?: string;
}

/**
 * M0 H-009/H-010 hardening, now completed by M22 T4:
 * - the **EdDSA-signed update manifest** is fetched from the pinned tag and
 *   its detached signature verified over the exact bytes before anything
 *   else is trusted (`lib/updateManifest`, fail closed);
 * - the artifact streams to a temp file with a size cap (no full-buffer
 *   `arrayBuffer()` of a possibly huge response);
 * - the payload is accepted only when its SHA-256 equals the manifest's
 *   `artifact_sha256` **and** the unsigned `.sha256` sidecar agrees —
 *   a tampered artifact or a mismatched sidecar fails closed (A1);
 * - the manifest's version must equal the pinned extension version;
 * - the install is atomic (tmp + rename, same directory) and only then
 *   chmod'ed/executed;
 * - an installed binary whose `braid --version` no longer matches the
 *   recorded release is refreshed (H-009: upgrade when versions differ).
 *
 * Exported for the M22 T4 pipeline tests (`bootstrap.test.ts`); production
 * callers go through `ensureBraidInstalledAndRunning`.
 */
export async function downloadVerifiedBinary(
  dest: string,
  options: DownloadOptions = {},
): Promise<void> {
  const doFetch = options.fetchImpl ?? ((url: string) => fetch(url));
  const pinned = pinnedReleaseUrls();
  const fetchText = async (url: string, label: string): Promise<string> => {
    const res = await doFetch(url);
    if (!res.ok) throw new Error(`${label} fetch failed (${res.status})`);
    return res.text();
  };
  const manifestTextPromise = fetchText(pinned.manifest, "manifest");
  const signaturePromise = fetchText(pinned.manifestSig, "manifest signature");
  const sidecarPromise = fetchText(pinned.sha256, "sha256");

  const manifest = verifyManifestSignature(
    await manifestTextPromise,
    (await signaturePromise).trim(),
    options.publicKeyHex,
  );

  const res = await doFetch(pinned.asset);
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

  // M22 T4: verify BEFORE chmod/rename/exec — the signed manifest pins the
  // digest, and the legacy sidecar must independently agree with it.
  const digest = sha256Hex(new Uint8Array(fs.readFileSync(tmpBin)));
  const sidecar =
    (await sidecarPromise).trim().split(/\s+/).at(0)?.toLowerCase() ?? "";
  if (!sidecar || sidecar !== manifest.artifact_sha256) {
    fs.rmSync(tmpBin, { force: true });
    throw new Error(
      "the unsigned sha256 sidecar disagrees with the signed manifest",
    );
  }
  assertManifestPinsArtifact(
    manifest,
    digest,
    options.pinnedVersion ?? EXTENSION_VERSION,
  );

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

/**
 * M22 T4 (`docs/milestones/M22.md`): "…or defers to the app's updater."
 * Thrown instead of downloading when ContextBraid.app owns the engine —
 * the app's updater (M21/M22 signing + `braid update`) is the only trusted
 * writer for an app-owned install, so the bootstrap refuses to fetch.
 */
export class AppUpdaterOwnsUpdatesError extends Error {
  constructor(appPath: string) {
    super(
      `ContextBraid.app is installed at ${appPath}; its updater owns engine updates — launch the app to refresh, then re-run setup.`,
    );
    this.name = "AppUpdaterOwnsUpdatesError";
  }
}

/** The install decision the bootstrap takes (pure, M24-testable). */
export type InstallPlan =
  | { action: "download-and-register" }
  | { action: "register-cli"; cliPath: string }
  | { action: "defer-to-app-updater"; appPath: string };

/**
 * M22 T4 decision table. The download branch is always the
 * manifest-verified pipeline; an app-owned install with a stale engine
 * never downloads (the app's updater owns versions).
 */
export function planInstall(
  detection: BraidInstall | null,
  cliStale: boolean,
): InstallPlan {
  if (detection === null) {
    return { action: "download-and-register" };
  }
  if (detection.kind === "app") {
    return cliStale
      ? { action: "defer-to-app-updater", appPath: detection.path }
      : { action: "register-cli", cliPath: INSTALL_BIN };
  }
  return cliStale
    ? { action: "download-and-register" }
    : { action: "register-cli", cliPath: detection.path };
}

/** Injected seams for `ensureBraidInstalledAndRunning` (M24: fakes, not sleeps). */
export interface InstallDeps {
  /** Detects the installed app/CLI surfaces (`lib/appInstall`). */
  detect(): BraidInstall | null;
  /** Whether the app-owned CLI binary needs a refresh (H-009). */
  cliStale(): Promise<boolean>;
  /** The manifest-verified download into `INSTALL_BIN` (M22 T4). */
  download(): Promise<void>;
  /** Runs `braid install [extension-id]` with the given CLI. */
  register(cliPath: string, extraExtId?: string): Promise<void>;
}

const realDeps: InstallDeps = {
  detect: () => detectBraidInstall(fs, { homeDir: os.homedir() }),
  cliStale: () => needsRefresh(INSTALL_BIN),
  download: async () => {
    await downloadVerifiedBinary(INSTALL_BIN);
    markQuarantine(INSTALL_BIN);
    const ver = await installedVersion(INSTALL_BIN);
    if (ver) fs.writeFileSync(VERSION_SIDECAR, `${ver}\n`, { mode: 0o600 });
  },
  register: (cliPath: string, extraExtId?: string) => {
    const args = ["install"];
    if (extraExtId && extraExtId.trim().length > 0) {
      args.push(extraExtId.trim());
    }
    return execFileAsync(cliPath, args).then(() => undefined);
  },
};

export async function ensureBraidInstalledAndRunning(
  extraExtId?: string,
  deps: InstallDeps = realDeps,
): Promise<void> {
  fs.mkdirSync(path.dirname(INSTALL_BIN), { recursive: true });
  const plan = planInstall(deps.detect(), await deps.cliStale());
  switch (plan.action) {
    case "download-and-register":
      await deps.download();
      await deps.register(INSTALL_BIN, extraExtId);
      return;
    case "register-cli":
      await deps.register(plan.cliPath, extraExtId);
      return;
    case "defer-to-app-updater":
      throw new AppUpdaterOwnsUpdatesError(plan.appPath);
  }
}

export async function runBraidInstall(extensionId?: string): Promise<void> {
  await ensureBraidInstalledAndRunning(extensionId);
}
