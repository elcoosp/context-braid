import { describe, expect, it } from "vitest";
import { buildDetailMarkdown, chartForAppearance } from "./detail";
import { sessionRowViewModel } from "./rows";
import { NOW_MS, makePr, makeProject, makeTab } from "./fixtures";

/**
 * The detail-pane markdown builder (M101 T1) — pure function returning the
 * exact markdown the pre-M101 cockpit assembled inline, so the rendered
 * detail stays identical (M101 T4: keep behaviour identical).
 */
describe("view-model/detail", () => {
  it("assembles the editor-tab detail markdown", () => {
    const proj = makeProject({
      favorite_editor: "code",
      last_commit_sha: "abc1234",
      last_commit_msg: "feat: add the streaming seam",
      last_commit_ts: Math.floor((NOW_MS - 7_200_000) / 1000),
      recent_prs: [makePr()],
      sparkline_png_path: "/tmp/spark.png",
    });
    const tab = makeTab({ browser: "editor", status: "idle" });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const md = buildDetailMarkdown(proj, row, null, NOW_MS);

    expect(md).not.toContain("## context-braid");
    expect(md).toContain("> **VS Code** · `~/Dev/context-braid`");
    expect(md).toContain("![](file:///tmp/spark.png)");
    expect(md).toContain("**HEAD** `abc1234` · feat: add the streaming seam");
    expect(md).toContain("(2h ago)");
  });

  it("uses the working action and intent for agent tabs", () => {
    const proj = makeProject();
    const tab = makeTab({
      status: "working",
      context_snippet: "Refactor auth — writing tests",
      title: "Fix the login redirect",
    });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const md = buildDetailMarkdown(proj, row, null, NOW_MS);

    expect(md).toContain("> **Refactor auth**  \n> *Fix the login redirect*");
  });

  it("caps the merged-PR block at three entries", () => {
    const proj = makeProject({
      recent_prs: [
        makePr({ number: 1 }),
        makePr({ number: 2 }),
        makePr({ number: 3 }),
        makePr({ number: 4 }),
      ],
    });
    const tab = makeTab({ status: "idle" });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const md = buildDetailMarkdown(proj, row, null, NOW_MS);

    // M104: the merged-PR list rides the repo header accessory, not the detail.
    expect(md).not.toContain("Recently Merged PRs");
    expect(md).toContain("HEAD");
    expect(md).not.toContain("## context-braid");
  });
});

/**
 * M104 T2 (`docs/milestones/M104.md`), quoted for plan fidelity:
 *
 * > **T2.** Retina/dark-mode charts from the graphics service (M109,
 * > integrated when it lands); consistent status glyphs …
 *
 * M109 landed the `GraphicsService` seam with light/dark × @1x/@2x
 * variants, but the payload only ever carried the light @1x path — these
 * tests pin the appearance-aware integration: the daemon renders the dark
 * variant through the real service, the wire carries it additively and the
 * cockpit picks the variant matching Raycast's `environment.appearance`.
 */
describe("M104 T2 — appearance-aware charts", () => {
  it("picks the dark variant the daemon rendered for dark appearance", () => {
    const proj = makeProject({
      sparkline_png_path: "/tmp/cache/light.png",
      sparkline_png_path_dark: "/tmp/cache/dark.png",
    });
    expect(chartForAppearance(proj, "dark")).toBe("/tmp/cache/dark.png");
    expect(chartForAppearance(proj, "light")).toBe("/tmp/cache/light.png");
  });

  it("falls back to the light chart when the daemon predates the dark field", () => {
    const proj = makeProject({
      sparkline_png_path: "/tmp/cache/light.png",
      sparkline_png_path_dark: "",
    });
    expect(chartForAppearance(proj, "dark")).toBe("/tmp/cache/light.png");
  });

  it("renders the appearance-matched chart into the detail markdown", () => {
    const proj = makeProject({
      sparkline_png_path: "/tmp/light.png",
      sparkline_png_path_dark: "/tmp/dark.png",
    });
    const tab = makeTab({ status: "idle" });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const dark = buildDetailMarkdown(proj, row, null, NOW_MS, "dark");
    expect(dark).toContain("![](file:///tmp/dark.png)");
    expect(dark).not.toContain("/tmp/light.png");
    const light = buildDetailMarkdown(proj, row, null, NOW_MS, "light");
    expect(light).toContain("![](file:///tmp/light.png)");
  });
});
