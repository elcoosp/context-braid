import fs from "node:fs";

/**
 * M106 T1 (`docs/milestones/M106.md`): the install-detection seam. The
 * extension no longer downloads a binary on its own — it detects what is
 * already installed (the ContextBraid.app bundle, the Homebrew CLI, the
 * M0-era Application Support install) and points the user at the real
 * install path (Homebrew cask / DMG / `braid install`) when nothing is.
 *
 * The filesystem surface is injectable so the detection matrix is tested
 * without touching the host (M24: fakes, not sleeps).
 */

export interface AppInstallFs {
  existsSync(path: string): boolean;
}

/** One detected install site. */
export interface BraidInstall {
  /** `app` = the ContextBraid.app bundle, `cli` = a usable `braid` binary. */
  kind: "app" | "cli";
  /** The detected path. */
  path: string;
}

export const APP_BUNDLE_PATH = "/Applications/ContextBraid.app";
export const HOMEBREW_CLI_PATHS = [
  "/opt/homebrew/bin/braid",
  "/usr/local/bin/braid",
];

/** The install command the guidance surfaces (T1). The Homebrew cask is
 * not published yet (`brew install --cask context-braid` 404s), so the
 * guidance points at the CLI's own installer instead of a dead command. */
export const INSTALL_COMMAND = "braid install";

/** Detects the installed ContextBraid surfaces (app first, then CLI). */
export function detectBraidInstall(
  fsLike: AppInstallFs = fs,
  options: { appPath?: string; homeDir?: string } = {},
): BraidInstall | null {
  const appPath = options.appPath ?? APP_BUNDLE_PATH;
  if (fsLike.existsSync(appPath)) {
    return { kind: "app", path: appPath };
  }
  for (const cli of HOMEBREW_CLI_PATHS) {
    if (fsLike.existsSync(cli)) {
      return { kind: "cli", path: cli };
    }
  }
  // The M0-era install (v0.2 users): the Application Support binary is a
  // valid CLI for the upgrade path (A2: v0.2 users keep working).
  if (options.homeDir) {
    const legacy = `${options.homeDir}/Library/Application Support/ContextBraid/bin/braid`;
    if (fsLike.existsSync(legacy)) {
      return { kind: "cli", path: legacy };
    }
  }
  return null;
}

/** The guidance the UI shows when no install is detected (T1). */
export function installGuidance(detection: BraidInstall | null): {
  headline: string;
  command: string;
  explanation: string;
} {
  if (detection?.kind === "cli") {
    return {
      headline: "ContextBraid CLI detected",
      command: `${detection.path} install`,
      explanation:
        "Registering the browser extension with the existing CLI install.",
    };
  }
  if (detection?.kind === "app") {
    return {
      headline: "ContextBraid.app detected",
      command: "open /Applications/ContextBraid.app",
      explanation:
        "The native app owns the daemon; the extension registers with it.",
    };
  }
  return {
    headline: "Install ContextBraid.app",
    command: INSTALL_COMMAND,
    explanation:
      "Install the signed release bundle or CLI, run `braid install`, then re-run setup.",
  };
}
