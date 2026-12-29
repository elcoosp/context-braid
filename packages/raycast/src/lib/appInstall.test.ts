import { describe, expect, it } from "vitest";
import {
  APP_BUNDLE_PATH,
  INSTALL_COMMAND,
  detectBraidInstall,
  installGuidance,
  type AppInstallFs,
} from "./appInstall";

/**
 * M106 T1/A2 (`docs/milestones/M106.md`), quoted for plan-fidelity:
 *
 * > **T1.** … replace auto-download with "Install ContextBraid.app"
 * > guidance (Homebrew cask/DMG/deeplink) and detection of the installed
 * > app.
 * > **A2.** Upgrade path from v0.2 users is documented and tested.
 */
function fsWith(paths: string[]): AppInstallFs {
  return { existsSync: (path: string) => paths.includes(path) };
}

describe("lib/appInstall (M106 T1)", () => {
  it("detects the app bundle before any CLI", () => {
    const detection = detectBraidInstall(
      fsWith([APP_BUNDLE_PATH, "/opt/homebrew/bin/braid"]),
    );
    expect(detection).toEqual({ kind: "app", path: APP_BUNDLE_PATH });
  });

  it("detects the Homebrew CLI on either prefix", () => {
    expect(detectBraidInstall(fsWith(["/opt/homebrew/bin/braid"]))).toEqual({
      kind: "cli",
      path: "/opt/homebrew/bin/braid",
    });
    expect(detectBraidInstall(fsWith(["/usr/local/bin/braid"]))).toEqual({
      kind: "cli",
      path: "/usr/local/bin/braid",
    });
  });

  it("recognizes the v0.2 Application Support install (A2 upgrade path)", () => {
    const home = "/Users/alice";
    const detection = detectBraidInstall(
      fsWith([`${home}/Library/Application Support/ContextBraid/bin/braid`]),
      {
        homeDir: home,
      },
    );
    expect(detection?.kind).toBe("cli");
    const guidance = installGuidance(detection);
    expect(guidance.command).toContain("install");
  });

  it("returns null when nothing is installed", () => {
    expect(detectBraidInstall(fsWith([]))).toBeNull();
  });

  it("guides an absent install to the local installer, never a download", () => {
    const guidance = installGuidance(null);
    expect(guidance.headline).toBe("Install ContextBraid.app");
    expect(guidance.command).toBe(INSTALL_COMMAND);
    // Store compliance (A1): no binary URL anywhere in the guidance.
    expect(guidance.command).not.toContain("http");
    expect(guidance.explanation.toLowerCase()).not.toContain("download");
  });
});
