import { describe, expect, it } from "vitest";
import { Color, Icon } from "@context-braid/testkit/raycast-api";
import { filterProjects, sectionSubtitle, sessionRowViewModel } from "./rows";
import { NOW_MS, makeProject, makeTab } from "./fixtures";

/**
 * Row-level cockpit view-models (M101 T1): the project filter, the section
 * subtitle and the per-session row model — pure functions with the clock
 * injected. The accessory composition keeps the M37 adapter-health warning
 * (degraded canary, blind badge) and the reference-stable row key.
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

    expect(filterProjects(projects, "attention").map((p) => p.repo_name)).toEqual(["att"]);
    expect(filterProjects(projects, "working").map((p) => p.repo_name)).toEqual(["work"]);
    expect(filterProjects(projects, "editor").map((p) => p.repo_name)).toEqual(["edit"]);
    expect(filterProjects(projects, "all")).toHaveLength(3);
  });

  it("composes the section subtitle from branch, dirt, windows and mute", () => {
    const proj = makeProject({
      git_branch: "main",
      dirty_files: 3,
      tabs: [makeTab(), makeTab({ tab_id: 2 })],
      muted_until_ms: NOW_MS + 10 * 60_000,
    });
    expect(sectionSubtitle(proj, NOW_MS)).toBe(
      "⎇ main  •  3 modified  •  2 windows  •  Muted 10m",
    );
  });

  it("omits the muted and branch parts when absent", () => {
    const proj = makeProject({ git_branch: "", dirty_files: 0, tabs: [makeTab()] });
    expect(sectionSubtitle(proj, NOW_MS)).toBe("clean  •  1 window");
  });

  it("builds the row view model with truncated subtitle and stable key", () => {
    const proj = makeProject();
    const tab = makeTab({
      status: "working",
      context_snippet: "Refactor authentication — writing tests",
      title: "Fix the login redirect",
    });
    const row = sessionRowViewModel(proj, tab, { showDetail: true, nowMs: NOW_MS });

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

  it("truncates long subtitles at 26 characters with an ellipsis", () => {
    const proj = makeProject();
    const tab = makeTab({
      status: "working",
      context_snippet: "Refactor authentication subsystem — writing tests",
    });
    const row = sessionRowViewModel(proj, tab, { showDetail: true, nowMs: NOW_MS });
    expect(row.subtitle).toBe("Refactor authentication s…");
    expect(row.subtitle.length).toBe(26);
  });

  it("composes accessories: age when detail is hidden, incognito, degraded, badge, tag", () => {
    const proj = makeProject();
    const tab = makeTab({
      incognito: true,
      adapter_health: { adapter_id: "zai", state: "degraded", failed_checks: ["selector"] },
    });

    const withDetail = sessionRowViewModel(proj, tab, { showDetail: true, nowMs: NOW_MS });
    const loose = (accs: typeof withDetail.accessories) =>
      accs as Array<{
        text?: string;
        tooltip?: string;
        icon?: unknown;
        tag?: { value: string; color: unknown };
      }>;

    expect(loose(withDetail.accessories).find((a) => a.text)).toBeUndefined();
    expect(loose(withDetail.accessories).some((a) => a.tooltip === "Private window")).toBe(true);
    expect(loose(withDetail.accessories).some((a) => a.tooltip === "Adapter degraded")).toBe(true);
    expect(loose(withDetail.accessories).some((a) => a.tag?.value === "Working")).toBe(true);

    const withoutDetail = sessionRowViewModel(proj, tab, { showDetail: false, nowMs: NOW_MS });
    const looseWithout = loose(withoutDetail.accessories);
    expect(looseWithout.find((a) => a.text)?.text).toBe("just now");
    expect(looseWithout[looseWithout.length - 1]).toEqual({
      tag: { value: "Working", color: Color.Blue },
    });
    // The browser badge rides just before the status tag and carries the
    // registry display name in its tooltip.
    const badge = looseWithout.find((a) => a.tooltip === "Chrome");
    expect(badge?.icon).toBeDefined();
  });
});
