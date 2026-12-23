import { describe, expect, it } from "vitest";
import { Color } from "@context-braid/testkit/raycast-api";
import { filterProjects, sessionRowViewModel } from "./rows";
import { NOW_MS, makeProject, makeTab } from "./fixtures";

/**
 * Row-level cockpit view-models (M101 T1): the project filter and the
 * per-session row model — pure functions with the clock injected. The
 * accessory composition keeps the M37 adapter-health warning (degraded
 * canary, blind badge) and the reference-stable row key.
 *
 * M104 (`docs/milestones/M104.md`) removes the 26-char subtitle squeeze —
 * "rows show truncated 26-char subtitles" — so session intents survive up
 * to 60 characters before the ellipsis, with the full text in the tooltip
 * (T3: meaningful tooltips).
 */
describe("view-model/rows", () => {
  it("filters projects by tab status and drops empty projects", () => {
    const attentionTab = makeTab({ status: "needs_attention", tab_id: 1 });
    const workingTab = makeTab({ status: "working", tab_id: 2 });
    const editorTab = makeTab({ browser: "editor", status: "idle", tab_id: 3 });
    const projects = [
      makeProject({ repo_name: "att", tabs: [attentionTab] }),
      makeProject({ repo_name: "work", tabs: [workingTab] }),
      makeProject({ repo_name: "edit", tabs: [editorTab] }),
    ];

    expect(
      filterProjects(projects, "attention").map((p) => p.repo_name),
    ).toEqual(["att"]);
    expect(filterProjects(projects, "working").map((p) => p.repo_name)).toEqual(
      ["work"],
    );
    expect(filterProjects(projects, "editor").map((p) => p.repo_name)).toEqual([
      "edit",
    ]);
    expect(filterProjects(projects, "all")).toHaveLength(3);
  });

  it("builds the row view model with stable key and metadata", () => {
    const proj = makeProject();
    const tab = makeTab({
      status: "working",
      context_snippet: "Refactor authentication — writing tests",
      title: "Fix the login redirect",
    });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });

    expect(row.key).toBe("chrome-11-21");
    expect(row.role.name).toBe("Z.ai");
    expect(row.meta.label).toBe("Working");
    expect(row.browser.label).toBe("Chrome");
    expect(row.workingAction).toBe("Refactor authentication");
    expect(row.taskDetail).toBe("Fix the login redirect");
    expect(row.subtitle).toBe("Refactor authentication");
    expect(row.age).toBe("just now");
    expect(row.keywords).toContain("context-braid");
    expect(row.keywords).toContain("main");
    expect(row.commits30d).toBe(10);
    expect(row.latestPr).toBeNull();
  });

  it("keeps 60-char subtitles intact (M104: no 26-char squeeze)", () => {
    const proj = makeProject();
    const intent = "Refactor the authentication subsystem for review";
    const tab = makeTab({ status: "working", title: intent });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    expect(row.subtitle).toBe(intent);
    expect(row.subtitle.length).toBeLessThanOrEqual(60);
  });

  it("truncates longer subtitles at 60 characters with an ellipsis", () => {
    const proj = makeProject();
    // 90 chars: under the intent cap (88-char intent keeps its own
    // behaviour), over the new 60-char row squeeze the milestone removes.
    const intent = "R".repeat(90);
    const tab = makeTab({ status: "working", title: intent });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    expect(row.subtitle).toBe(`${"R".repeat(59)}…`);
    expect(row.subtitle.length).toBe(60);
  });

  it("composes accessories: age when detail is hidden, incognito, degraded, badge, tag", () => {
    const proj = makeProject();
    const tab = makeTab({
      incognito: true,
      adapter_health: {
        adapter_id: "zai",
        state: "degraded",
        failed_checks: ["selector"],
      },
    });

    const withDetail = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    const loose = (accs: typeof withDetail.accessories) =>
      accs as Array<{
        text?: string;
        tooltip?: string;
        icon?: unknown;
        tag?: { value: string; color: unknown };
      }>;

    expect(loose(withDetail.accessories).find((a) => a.text)).toBeUndefined();
    expect(
      loose(withDetail.accessories).some((a) => a.tooltip === "Private window"),
    ).toBe(true);
    expect(
      loose(withDetail.accessories).some(
        (a) => a.tooltip === "Adapter degraded",
      ),
    ).toBe(true);
    expect(
      loose(withDetail.accessories).some((a) => a.tag?.value === "Working"),
    ).toBe(true);

    const withoutDetail = sessionRowViewModel(proj, tab, {
      showDetail: false,
      nowMs: NOW_MS,
    });
    const looseWithout = loose(withoutDetail.accessories);
    expect(looseWithout.find((a) => a.text)?.text).toBe("just now");
    // T3 (M104): the status tag is never colour-only — the label rides the
    // tag and the meaning rides a tooltip.
    expect(looseWithout[looseWithout.length - 1]).toEqual({
      tag: { value: "Working", color: Color.Blue },
      tooltip: "Working",
    });
    // The browser badge rides just before the status tag and carries the
    // registry display name in its tooltip.
    const badge = looseWithout.find((a) => a.tooltip === "Chrome");
    expect(badge?.icon).toBeDefined();
  });

  it("gives the editor role a meaningful tooltip on the status tag (T3)", () => {
    const proj = makeProject();
    const tab = makeTab({ browser: "editor", status: "idle" });
    const row = sessionRowViewModel(proj, tab, {
      showDetail: true,
      nowMs: NOW_MS,
    });
    expect(row.meta.label).toBe("Active");
    const statusAcc = row.accessories.at(-1) as {
      tag?: { value: string };
      tooltip?: string;
    };
    expect(statusAcc.tag?.value).toBe("Active");
    expect(statusAcc.tooltip).toBe("Active");
  });
});
