import { describe, expect, it } from "vitest";
import { buildDetailMarkdown } from "./detail";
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
    const row = sessionRowViewModel(proj, tab, { showDetail: true, nowMs: NOW_MS });
    const md = buildDetailMarkdown(proj, row, NOW_MS);

    expect(md).toContain("## context-braid");
    expect(md).toContain("> **VS Code** · `~/Dev/context-braid`");
    expect(md).toContain("![](file:///tmp/spark.png)");
    expect(md).toContain("**HEAD** `abc1234` · feat: add the streaming seam");
    expect(md).toContain("(2h ago)");
    expect(md).toContain("[#42](https://github.com/elcoosp/context-braid/pull/42) Add the matching engine");
    expect(md).toContain("Recently Merged PRs");
  });

  it("uses the working action and intent for agent tabs", () => {
    const proj = makeProject();
    const tab = makeTab({
      status: "working",
      context_snippet: "Refactor auth — writing tests",
      title: "Fix the login redirect",
    });
    const row = sessionRowViewModel(proj, tab, { showDetail: true, nowMs: NOW_MS });
    const md = buildDetailMarkdown(proj, row, NOW_MS);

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
    const row = sessionRowViewModel(proj, tab, { showDetail: true, nowMs: NOW_MS });
    const md = buildDetailMarkdown(proj, row, NOW_MS);

    expect(md).toContain("#1");
    expect(md).toContain("#3");
    expect(md).not.toContain("#4");
  });
});
