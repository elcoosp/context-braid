import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import {
  AppUpdaterOwnsUpdatesError,
  INSTALL_BIN,
  downloadVerifiedBinary,
  ensureBraidInstalledAndRunning,
  pinnedReleaseUrls,
  planInstall,
} from "./bootstrap";
import type { BraidInstall } from "./lib/appInstall";
import { verifyManifestSignature } from "./lib/updateManifest";

const VECTOR_DIR = path.resolve(
  fileURLToPath(new URL(import.meta.url)),
  "../../../testkit/src/vectors/update-manifest",
);

/**
 * M106 T2 (`docs/milestones/M106.md`): "If a bootstrap remains, verify
 * signature/checksum and version-pin to the extension." The release URLs
 * pin to the extension's own version tag — the floating `latest` alias is
 * gone — and the checksum verification stays in the download path.
 */
describe("bootstrap release pinning (M106 T2)", () => {
  it("pins the asset and checksum to the extension's version tag", () => {
    const urls = pinnedReleaseUrls("0.2.0");
    expect(urls.asset).toBe(
      "https://github.com/elcoosp/context-braid/releases/download/v0.2.0/braid-macos-universal",
    );
    expect(urls.sha256).toBe(
      "https://github.com/elcoosp/context-braid/releases/download/v0.2.0/braid-macos-universal.sha256",
    );
    expect(urls.asset).not.toContain("/latest/");
  });

  it("accepts an explicit version for tests and rollbacks", () => {
    expect(pinnedReleaseUrls("0.3.0").asset).toContain("v0.3.0");
  });

  it("pins the signed update manifest and its signature sidecar (M22 T4)", () => {
    const urls = pinnedReleaseUrls("0.2.0");
    expect(urls.manifest).toBe(
      "https://github.com/elcoosp/context-braid/releases/download/v0.2.0/braid-update-manifest.json",
    );
    expect(urls.manifestSig).toBe(
      "https://github.com/elcoosp/context-braid/releases/download/v0.2.0/braid-update-manifest.json.sig",
    );
    expect(urls.manifest).not.toContain("/latest/");
  });
});

describe("install planning (M22 T4: verify against the signed manifest or defer)", () => {
  it("downloads (manifest-verified) only when nothing is installed", () => {
    expect(planInstall(null, true).action).toBe("download-and-register");
    expect(planInstall(null, false).action).toBe("download-and-register");
  });

  it("registers an existing CLI without touching the network", () => {
    const cli: BraidInstall = { kind: "cli", path: "/opt/homebrew/bin/braid" };
    const plan = planInstall(cli, false);
    expect(plan).toEqual({
      action: "register-cli",
      cliPath: "/opt/homebrew/bin/braid",
    });
  });

  it("refreshes a stale CLI through the manifest-verified download", () => {
    const cli: BraidInstall = {
      kind: "cli",
      path: "/Users/u/Library/Application Support/ContextBraid/bin/braid",
    };
    expect(planInstall(cli, true).action).toBe("download-and-register");
  });

  it("defers to the app's updater when the app owns a stale engine", () => {
    const app: BraidInstall = {
      kind: "app",
      path: "/Applications/ContextBraid.app",
    };
    const plan = planInstall(app, true);
    expect(plan).toEqual({
      action: "defer-to-app-updater",
      appPath: "/Applications/ContextBraid.app",
    });
  });

  it("registers through the app-owned CLI when it is current", () => {
    const app: BraidInstall = {
      kind: "app",
      path: "/Applications/ContextBraid.app",
    };
    const plan = planInstall(app, false);
    expect(plan.action).toBe("register-cli");
  });
});

describe("ensureBraidInstalledAndRunning wiring (M22 T4)", () => {
  const appDetection: BraidInstall = {
    kind: "app",
    path: "/Applications/ContextBraid.app",
  };

  function fakeDeps(
    overrides: Partial<
      Parameters<typeof ensureBraidInstalledAndRunning>[1]
    > = {},
  ) {
    const calls: string[] = [];
    const deps = {
      detect: vi.fn(() => null),
      cliStale: vi.fn(async () => true),
      download: vi.fn(async () => {
        calls.push("download");
      }),
      register: vi.fn(async (cliPath: string) => {
        calls.push(`register:${cliPath}`);
      }),
      ...overrides,
    };
    return { deps, calls };
  }

  it("never downloads when the app's updater owns the engine", async () => {
    const { deps, calls } = fakeDeps({ detect: vi.fn(() => appDetection) });
    await expect(
      ensureBraidInstalledAndRunning(undefined, deps),
    ).rejects.toThrow(AppUpdaterOwnsUpdatesError);
    expect(calls).not.toContain("download");
    expect(calls).not.toContain("register");
  });

  it("downloads only through the manifest-verified path, then registers", async () => {
    const { deps, calls } = fakeDeps();
    await ensureBraidInstalledAndRunning(undefined, deps);
    expect(calls[0]).toBe("download");
    expect(deps.register).toHaveBeenCalledWith(INSTALL_BIN, undefined);
  });

  it("registers a current CLI without downloading", async () => {
    const { deps, calls } = fakeDeps({
      detect: vi.fn((): BraidInstall | null => ({
        kind: "cli",
        path: "/usr/local/bin/braid",
      })),
      cliStale: vi.fn(async () => false),
    });
    await ensureBraidInstalledAndRunning(undefined, deps);
    expect(calls.every((c) => c.startsWith("register"))).toBe(true);
    expect(deps.register).toHaveBeenCalledWith(
      "/usr/local/bin/braid",
      undefined,
    );
  });

  it("passes the extension id to the registration argv", async () => {
    const { deps } = fakeDeps();
    await ensureBraidInstalledAndRunning("ext-123", deps);
    expect(deps.register).toHaveBeenCalledWith(INSTALL_BIN, "ext-123");
  });
});

describe("manifest-verified download pipeline (M22 T4)", () => {
  const manifestJson = fs.readFileSync(
    path.join(VECTOR_DIR, "braid-update-manifest.json"),
    "utf8",
  );
  const manifestSig = fs
    .readFileSync(
      path.join(VECTOR_DIR, "braid-update-manifest.json.sig"),
      "utf8",
    )
    .trim();
  const artifact = fs.readFileSync(path.join(VECTOR_DIR, "artifact.bin"));
  const fixturePubkey = (
    JSON.parse(fs.readFileSync(path.join(VECTOR_DIR, "meta.json"), "utf8")) as {
      public_key_hex: string;
    }
  ).public_key_hex;

  it("rejects a signature-valid manifest whose artifact hash disagrees", async () => {
    // Sanity: the vector itself verifies.
    expect(() =>
      verifyManifestSignature(manifestJson, manifestSig, fixturePubkey),
    ).not.toThrow();
    // The pipeline refuses a bundle whose artifact does not match the pin
    // (A1: tampered payload), even though the signature is valid.
    const flipped = new Uint8Array(artifact);
    flipped[0] ^= 0xff;
    const manifestSha = (
      JSON.parse(manifestJson) as { artifact_sha256: string }
    ).artifact_sha256;
    const serve = (url: string): Response => {
      if (url.endsWith(".sig"))
        return new Response(manifestSig, { status: 200 });
      if (url.endsWith("manifest.json")) {
        return new Response(manifestJson, { status: 200 });
      }
      if (url.endsWith(".sha256")) {
        return new Response(`${manifestSha}\n`, { status: 200 });
      }
      return new Response(flipped, { status: 200 });
    };
    const dest = path.join(
      fs.mkdtempSync(path.join(os.tmpdir(), "braid-m22-")),
      "braid",
    );
    await expect(
      downloadVerifiedBinary(dest, {
        fetchImpl: serve,
        pinnedVersion: "1.1.0",
        publicKeyHex: fixturePubkey,
      }),
    ).rejects.toThrow(/sha256|manifest/i);
    expect(fs.existsSync(dest)).toBe(false);
  });
});
