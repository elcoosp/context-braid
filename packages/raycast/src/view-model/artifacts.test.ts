import { describe, expect, it } from "vitest";
import {
  filterArtifacts,
  formatBytes,
  safetyBadge,
  previewDetail,
  type ArtifactRow,
} from "./artifacts";
import type { Artifact } from "@context-braid/client";

function makeArtifact(overrides: Partial<Artifact> = {}): Artifact {
  return {
    id: "art-0123456789abcdef-build-zip",
    kind: "archive",
    size: 1536,
    name: "my-repo--build.zip",
    sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    source: { session: "sess-1", platform: "zai", url: null },
    location: { repo: "/work/my-repo", worktree: null },
    created_at_ms: 1_760_000_000_000,
    state: "inspected",
    safety_report: { verdict: "clean", notes: "" },
    provenance: { captured_at_ms: 1_760_000_000_000, origin: "adapter" },
    ...overrides,
  } as Artifact;
}

describe("view-model/artifacts (M139 T1)", () => {
  it("formats sizes in the byte units the list accessories show", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(5 * 1024 * 1024)).toBe("5.0 MB");
  });

  it("maps the M134 safety verdicts to honest badges", () => {
    expect(safetyBadge(makeArtifact())?.value).toBe("safe");
    expect(
      safetyBadge(
        makeArtifact({ safety_report: { verdict: "suspicious", notes: "n" } }),
      )?.value,
    ).toBe("review");
    expect(
      safetyBadge(
        makeArtifact({ safety_report: { verdict: "blocked", notes: "n" } }),
      )?.value,
    ).toBe("blocked");
    expect(
      safetyBadge(
        makeArtifact({ safety_report: { verdict: "pending", notes: "n" } }),
      )?.value,
    ).toBe("uninspected");
    expect(
      safetyBadge(makeArtifact({ safety_report: { notes: "" } }))?.value,
    ).toBe("uninspected");
  });

  it("filters by repo, kind, state and the free-text query", () => {
    const rows: ArtifactRow[] = [
      { artifact: makeArtifact(), repoLabel: "my-repo" },
      {
        artifact: makeArtifact({
          id: "art-fedcba-fix-patch",
          kind: "patch",
          name: "other-repo--fix.patch",
          state: "applied",
          location: { repo: "/work/other-repo", worktree: null },
        }),
        repoLabel: "other-repo",
      },
    ];
    const all = filterArtifacts(rows, { query: "", kind: "all", state: "all" });
    expect(all).toHaveLength(2);

    expect(
      filterArtifacts(rows, { query: "", kind: "patch", state: "all" }),
    ).toHaveLength(1);
    expect(
      filterArtifacts(rows, { query: "", kind: "all", state: "applied" }),
    ).toHaveLength(1);
    expect(
      filterArtifacts(rows, { query: "my-repo", kind: "all", state: "all" }),
    ).toHaveLength(1);
    expect(
      filterArtifacts(rows, {
        query: "BUILD",
        kind: "all",
        state: "all",
      }),
    ).toHaveLength(1);
  });

  it("shapes the bounded preview payload into the detail markdown", () => {
    const tree = previewDetail({
      artifact_id: "art-1",
      preview_kind: "tree",
      entries: [
        { name: "src/main.rs", size: 12, is_dir: false },
        { name: "assets/", size: 0, is_dir: true },
      ],
      total_entries: 5200,
      entries_truncated: true,
      text_truncated: false,
    });
    expect(tree).toContain("src/main.rs");
    expect(tree).toContain("5,200");
    expect(tree).toContain("first 2");

    const text = previewDetail({
      artifact_id: "art-2",
      preview_kind: "diff",
      total_entries: 0,
      entries_truncated: false,
      text: "--- a/main.rs",
      text_truncated: true,
    });
    expect(text).toContain("--- a/main.rs");
    expect(text).toMatch(/truncated/i);
  });

  it("renders an honest empty tree when the daemon omits the entries list (M129 U-012 class)", () => {
    // A `tree` preview whose entries list is absent must not crash the
    // detail pane (the strictness error the missing raycast typecheck gate
    // hid) — it renders as an explained empty tree instead.
    const tree = previewDetail({
      artifact_id: "art-3",
      preview_kind: "tree",
      total_entries: 0,
      entries_truncated: false,
      text_truncated: false,
    } as never);
    expect(tree).toContain("0 entries");
  });
});
