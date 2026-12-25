import { describe, expect, it } from "vitest";
import { SESSION_GLYPHS } from "../designTokens.gen";
import { repoHeaderViewModel } from "./repoHeader";
import { NOW_MS, makePr, makeProject, makeTab } from "./fixtures";

/**
 * Repo-header view-model (M104 T1, `docs/milestones/M104.md`).
 *
 * The first failing test encodes the milestone's acceptance criteria, quoted
 * for plan-fidelity:
 *
 * > **T1.** Section per repo (header accessories: branch, dirty, ahead/
 * > behind, CI, PR) and items per session; detail shows turn timeline,
 * > artifact list and context actions.
 * > **T3.** Accessibility: meaningful titles/tooltips, no color-only meaning.
 *
 * The header carries the repo-level data exactly once, as labelled text (the
 * per-tab detail stops repeating it). The wire (`ProjectWorkspace`, M6) does
 * not carry ahead/behind counters — the header renders the fields the
 * dashboard actually ships and the deviation is recorded in the PR body.
 */
describe("view-model/repoHeader (M104 T1/T3)", () => {
  it("labels branch, dirty count, CI state, latest PR and windows on the header line", () => {
    const proj = makeProject({
      git_branch: "main",
      dirty_files: 3,
      main_ci_status: "success",
      recent_prs: [makePr()],
      tabs: [makeTab(), makeTab({ tab_id: 2 })],
    });

    const header = repoHeaderViewModel(proj, NOW_MS);

    expect(header.title).toBe("context-braid");
    expect(header.subtitle).toBe(
      "⎇ main  •  3 modified  •  CI passing  •  PR #42  •  2 windows",
    );
    expect(header.ci).toEqual({
      label: "CI passing",
      icon: {
        source: SESSION_GLYPHS.completed.icon,
        tintColor: SESSION_GLYPHS.completed.tintColor,
      },
    });
    expect(header.pr?.label).toBe("PR #42");
    expect(header.pr?.tooltip).toBe("#42 Add the matching engine");
    expect(header.keywords).toContain("main");
  });

  it("labels every CI state with text, never colour alone (T3)", () => {
    for (const [status, label] of [
      ["success", "CI passing"],
      ["failure", "CI failing"],
      ["pending", "CI pending"],
    ] as const) {
      const header = repoHeaderViewModel(
        makeProject({ main_ci_status: status, tabs: [makeTab()] }),
        NOW_MS,
      );
      expect(header.ci?.label).toBe(label);
      expect(header.subtitle).toContain(label);
    }
  });

  it("omits absent CI and PR accessories and keeps the clean label", () => {
    const header = repoHeaderViewModel(
      makeProject({
        git_branch: "",
        dirty_files: 0,
        main_ci_status: "",
        recent_prs: [],
        tabs: [makeTab()],
      }),
      NOW_MS,
    );
    expect(header.ci).toBeNull();
    expect(header.pr).toBeNull();
    expect(header.subtitle).toBe("clean  •  1 window");
  });

  it("keeps the mute remainder on the header line", () => {
    const header = repoHeaderViewModel(
      makeProject({ tabs: [makeTab()], muted_until_ms: NOW_MS + 5 * 60_000 }),
      NOW_MS,
    );
    expect(header.subtitle).toContain("Muted 5m");
  });

  it("rides the wire's newest-first recent_prs convention for the PR accessory", () => {
    // The dashboard's `recent_prs` is newest-first (the pre-M104 row model
    // and the "Open Latest PR" action both read index 0 as the newest).
    const header = repoHeaderViewModel(
      makeProject({
        recent_prs: [
          makePr({ number: 42, title: "Add the matching engine" }),
          makePr({ number: 7, title: "Old" }),
        ],
        tabs: [makeTab()],
      }),
      NOW_MS,
    );
    expect(header.pr?.label).toBe("PR #42");
    expect(header.pr?.tooltip).toBe("#42 Add the matching engine");
  });
});
