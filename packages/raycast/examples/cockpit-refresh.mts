/**
 * M104 example + bench — the cockpit design-refresh view-models without
 * Raycast (`docs/milestones/M104.md`).
 *
 * Builds a 300-session dashboard (30 repos × 10 tabs — the M104 A2 scale),
 * renders every repo header, row view-model and turn timeline offline and
 * prints the A2 numbers: one full view-model pass over 300 sessions must
 * stay well inside the "row render and search perform without lag" bar.
 *
 * Run (the `tsconfig.bench.json` alias resolves `@raycast/api` to the
 * shared testkit mock — the vitest alias, applied to direct tsx runs):
 *
 *   pnpm --filter context-braid-raycast run bench:cockpit
 */
import { repoHeaderViewModel } from "../src/view-model/repoHeader.ts";
import { filterProjects, sessionRowViewModel } from "../src/view-model/rows.ts";
import { buildTurnTimelineMarkdown, pickRepoSessions, type SessionSummary } from "../src/view-model/turnTimeline.ts";
import { makeProject, makeTab, NOW_MS } from "../src/view-model/fixtures.ts";
import type { ProjectWorkspace } from "@context-braid/client";

function dashboard(repos: number, tabsPerRepo: number): ProjectWorkspace[] {
  return Array.from({ length: repos }, (_, r) =>
    makeProject({
      repo_name: `repo-${r}`,
      git_branch: "main",
      dirty_files: r % 3,
      main_ci_status: ["success", "failure", "pending"][r % 3] ?? "success",
      recent_prs: r % 2 === 0 ? [{ number: 100 + r, title: `PR for repo ${r}`, url: "" }] : [],
      tabs: Array.from({ length: tabsPerRepo }, (_, t) =>
        makeTab({ tab_id: t + 1, status: t % 4 === 0 ? "needs_attention" : "working" }),
      ),
    }),
  );
}

function sessionsFor(projects: ProjectWorkspace[]): SessionSummary[] {
  return projects.flatMap((p, r) =>
    Array.from({ length: 2 }, (_, k) => ({
      id: `web:zai|default|conv-${r}-${k}`,
      kind: "web" as const,
      agent_id: "zai",
      conversation_id: `conv-${r}-${k}`,
      repo: p.repo_name,
      started_at_ms: NOW_MS - 3_600_000,
      last_activity_ms: NOW_MS - 60_000 * (k + 1),
      status: "live" as const,
      turn_count: 3 + k,
      artifact_count: k,
      archived: false,
    })),
  );
}

const projects = dashboard(30, 10);
const sessions = sessionsFor(projects);

// Warm-up + timed pass: the whole per-render view-model pipeline.
const start = performance.now();
let headerCount = 0;
for (let iteration = 0; iteration < 20; iteration += 1) {
  const visible = filterProjects(projects, "all");
  for (const proj of visible) {
    const header = repoHeaderViewModel(proj, NOW_MS);
    headerCount += header.subtitle.length > 0 ? 1 : 0;
    for (const tab of proj.tabs) {
      sessionRowViewModel(proj, tab, { showDetail: true, nowMs: NOW_MS });
    }
    const picked = pickRepoSessions(sessions, proj.repo_name, { limit: 5 });
    buildTurnTimelineMarkdown(picked, { nowMs: NOW_MS });
  }
}
const elapsedMs = performance.now() - start;
const perPassMs = elapsedMs / 20;

console.log(`M104 cockpit view-models over 300 sessions (30 repos × 10 tabs)`);
console.log(`  full view-model pass: ${perPassMs.toFixed(2)} ms/pass (20 passes, ${headerCount} headers)`);
console.log(`  budget: < 25 ms/pass for the A2 "300 items without lag" bar — ${perPassMs < 25 ? "PASS" : "FAIL"}`);
if (perPassMs >= 25) process.exit(1);

// Sample output for the example's readability.
const sample = projects[0];
console.log(`\nheader: ${sample.repo_name} — ${repoHeaderViewModel(sample, NOW_MS).subtitle}`);
console.log(buildTurnTimelineMarkdown(pickRepoSessions(sessions, sample.repo_name, { limit: 5 }), { nowMs: NOW_MS }));
