import { describe, expect, it } from "vitest";
import { pinnedReleaseUrls } from "./bootstrap";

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
});
