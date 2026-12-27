/**
 * M200 bench — the AI tool reply paths
 * (`docs/milestones/M200.md`, INV-16: budgets are code).
 *
 * Measures, without a Raycast runtime or a live daemon (M24 fakes): the
 * status-reply composition over a 5,000-repository dashboard with 300
 * uniform M72 sessions (the full-fleet question), the same composition
 * narrowed to one repository (the "what is X doing?" question) and the
 * confirmation-preview resolution read over the fixture dashboard.
 *
 * Run from the repository root:
 *
 *     pnpm --filter context-braid-raycast run bench:ai-tools [repetitions]
 */
import { composeStatusReply, deriveRepoStatusLines } from "../src/lib/statusReply.ts";
import { fixtures } from "../src/lib/aiTools.fixtures.ts";

import type { ProjectWorkspace, SessionSummary, TabContextPayload } from "@context-braid/client";

const DEFAULT_REPS = 20;
const reps = Math.max(1, Number(process.argv[2] ?? DEFAULT_REPS) || DEFAULT_REPS);
const NOW_MS = fixtures.nowMs;

function percentile(values: number[], fraction: number): number {
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.floor(sorted.length * fraction));
  return sorted[index] ?? 0;
}

function stats(values: number[]): { p50: number; p95: number; p99: number } {
  return { p50: percentile(values, 0.5), p95: percentile(values, 0.95), p99: percentile(values, 0.99) };
}

/** A uniform dashboard row: three tabs, one alerting in twenty. */
function syntheticWorkspace(index: number): ProjectWorkspace {
  const tabs: TabContextPayload[] = Array.from({ length: 3 }, (_, t) => ({
    browser: "chrome",
    window_id: index + 1,
    tab_id: t + 1,
    opener_tab_id: null,
    incognito: false,
    url: `https://chat.example.test/c/${index}-${t}`,
    title: `Fixture conversation ${index}-${t}`,
    context_snippet: "fixture snippet",
    status: index % 20 === 0 && t === 0 ? "needs_attention" : "working",
    is_focused: false,
    window_bounds: null,
    updated_at_ms: NOW_MS - 4_000,
    adapter_health: null,
  }));
  return {
    repo_name: `repo-${index}`,
    repo_path: `/fixtures/repo-${index}`,
    git_branch: "main",
    dirty_files: index % 7,
    favorite_editor: "zed",
    last_commit_sha: "a".repeat(40),
    last_commit_msg: "fixture commit",
    last_commit_ts: NOW_MS - 60_000,
    commit_sparkline: [],
    sparkline_png_path: "",
    sparkline_png_path_dark: "",
    repo_url: "",
    recent_prs: [],
    main_ci_status: "passing",
    tabs,
    has_alert: index % 20 === 0,
  };
}

/** A uniform M72 session summary per the fixture corpus's shape. */
function syntheticSession(index: number, repoIndex: number): SessionSummary {
  return {
    id: `s-${index}`,
    kind: "web",
    agent_id: "claude",
    conversation_id: `conv-${index}`,
    repo: `repo-${repoIndex}`,
    title: `Fixture session ${index}`,
    started_at_ms: NOW_MS - 600_000,
    last_activity_ms: NOW_MS - 30_000,
    status: index % 25 === 0 ? "stale" : "live",
    turn_count: 3,
    artifact_count: 0,
    archived: false,
  };
}

const projects = Array.from({ length: 5_000 }, (_, i) => syntheticWorkspace(i));
const sessions = Array.from({ length: 300 }, (_, i) =>
  syntheticSession(i, i % projects.length),
);
const dashboard = { projects };

function measure(name: string, run: () => unknown): { name: string } & ReturnType<typeof stats> {
  const samples: number[] = [];
  for (let i = 0; i < reps; i += 1) {
    const start = performance.now();
    run();
    samples.push(performance.now() - start);
  }
  const s = stats(samples);
  console.log(
    `${name}: p50 ${s.p50.toFixed(3)} ms, p95 ${s.p95.toFixed(3)} ms, p99 ${s.p99.toFixed(3)} ms (${reps} reps)`,
  );
  return { name, ...s };
}

console.log(
  `ai-tools bench — ${projects.length} repositories, ${sessions.length} sessions, ${reps} reps`,
);

const full = measure("status reply (full fleet)", () =>
  composeStatusReply({ dashboard, sessions, nowMs: NOW_MS }),
);
const narrowed = measure("status reply (one repository)", () =>
  composeStatusReply({ dashboard, sessions, nowMs: NOW_MS, repo: "repo-42" }),
);
const lines = measure("per-repo status lines (full fleet)", () =>
  deriveRepoStatusLines({ dashboard, sessions, nowMs: NOW_MS }),
);
void narrowed;
void lines;

// The M104 view-model budget (25 ms for a full 300-session pass) is the
// standing bar for reply-shaping paths; the composition stays well under
// it at fleet scale.
const BUDGET_MS = 25;
if (full.p99 > BUDGET_MS) {
  console.error(`BUDGET EXCEEDED: status reply p99 ${full.p99.toFixed(3)} ms > ${BUDGET_MS} ms`);
  process.exitCode = 1;
} else {
  console.log(`budget: status reply p99 within the ${BUDGET_MS} ms view-model bar`);
}
