/**
 * M105 bench — the four workflow commands' hot paths
 * (`docs/milestones/M105.md`, INV-16: budgets are code).
 *
 * Measures, without a browser or daemon (M24 fakes): the fuzzy Switch
 * Workspace ranking over a 5,000-workspace dashboard, the Agent Inbox
 * derive over 300 projects, the Search Sessions ranking over 5,000
 * uniform M72 summaries and the pin-candidate scoring over 50 repos for
 * one tab.
 *
 * Run from the repository root:
 *
 *     pnpm --filter context-braid-raycast run bench:workflow-commands [repetitions]
 */
import { InboxMemoryStore, inboxItems, pendingInbox } from "../src/lib/agentInbox.ts";
import { pinCandidates } from "../src/lib/pinTab.ts";
import { rankWorkspaces } from "../src/lib/workspaceSwitcher.ts";
import { searchSessions, type SessionSummary } from "../src/lib/sessionsSearch.ts";

import type { ProjectWorkspace, TabContextPayload } from "@context-braid/client";

const DEFAULT_REPS = 20;
const reps = Math.max(1, Number(process.argv[2] ?? DEFAULT_REPS) || DEFAULT_REPS);
const NOW_MS = 1_700_000_040_000;

function percentile(values: number[], fraction: number): number {
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.floor(sorted.length * fraction));
  return sorted[index] ?? 0;
}

function stats(values: number[]): { p50: number; p95: number; p99: number } {
  return { p50: percentile(values, 0.5), p95: percentile(values, 0.95), p99: percentile(values, 0.99) };
}

function syntheticWorkspace(index: number): ProjectWorkspace {
  const tabs: TabContextPayload[] = Array.from({ length: 3 }, (_, t) => ({
    browser: "chrome",
    window_id: index + 1,
    tab_id: t + 1,
    opener_tab_id: null,
    incognito: false,
    url: `https://chatgpt.com/c/${index}-${t}`,
    title: `Task ${index} — implement the streaming seam ${t}`,
    context_snippet: "Refactor authentication and write the tests",
    status: index % 5 === 0 ? "needs_attention" : "working",
    is_focused: false,
    window_bounds: null,
    updated_at_ms: NOW_MS - t * 1_000,
  }));
  return {
    repo_name: `repo-${index}`,
    repo_path: `/Users/alice/Dev/repo-${index}`,
    git_branch: index % 2 === 0 ? "main" : `feature/stream-${index}`,
    dirty_files: index % 7,
    favorite_editor: "zed",
    last_commit_sha: "abc1234",
    last_commit_msg: "feat: example",
    last_commit_ts: NOW_MS - index * 1_000,
    commit_sparkline: [],
    sparkline_png_path: "",
    repo_url: `https://github.com/elcoosp/repo-${index}`,
    recent_prs: [],
    main_ci_status: "",
    tabs,
    has_alert: index % 5 === 0,
  };
}

const WORKSPACES = Array.from({ length: 5_000 }, (_, i) => syntheticWorkspace(i));
const INBOX_DASHBOARD = Array.from({ length: 300 }, (_, i) => syntheticWorkspace(i));
const SESSIONS: SessionSummary[] = Array.from({ length: 5_000 }, (_, i) => ({
  id: `web:chrome|default|conv-${i}`,
  kind: i % 3 === 0 ? "cli" : "web",
  agent_id: i % 3 === 0 ? "claude-code" : "chrome",
  conversation_id: `conv-${i}`,
  repo: i % 2 === 0 ? `repo-${i % 300}` : null,
  title: i % 4 === 0 ? `login redirect task ${i}` : `unrelated task ${i}`,
  started_at_ms: NOW_MS - i * 1_000,
  last_activity_ms: NOW_MS - i * 500,
  status: i % 9 === 0 ? "stale" : "live",
  turn_count: i % 13,
  artifact_count: i % 3,
  archived: i % 17 === 0,
}));

const QUERY = "stream";

async function main(): Promise<void> {
  const store = new InboxMemoryStore();
  // Warm-up.
  rankWorkspaces(QUERY, WORKSPACES);
  inboxItems(INBOX_DASHBOARD, NOW_MS);
  searchSessions(SESSIONS, "login");
  await pendingInbox(INBOX_DASHBOARD, store, NOW_MS);

  const switcherMs: number[] = [];
  const inboxMs: number[] = [];
  const sessionsMs: number[] = [];
  const pinMs: number[] = [];
  for (let i = 0; i < reps; i++) {
    const tab = WORKSPACES[i % WORKSPACES.length].tabs[0];
    if (!tab) throw new Error("bench fixture produced no tab");

    let started = performance.now();
    const ranked = rankWorkspaces(QUERY, WORKSPACES);
    switcherMs.push(performance.now() - started);
    if (ranked.length === 0) throw new Error("switcher ranking drifted: expected matches");

    started = performance.now();
    const items = inboxItems(INBOX_DASHBOARD, NOW_MS);
    inboxMs.push(performance.now() - started);
    if (items.length === 0) throw new Error("inbox derive drifted: expected items");

    started = performance.now();
    await pendingInbox(INBOX_DASHBOARD, store, NOW_MS);
    inboxMs.push(performance.now() - started);

    started = performance.now();
    const found = searchSessions(SESSIONS, "login");
    sessionsMs.push(performance.now() - started);
    if (found.length === 0) throw new Error("session search drifted: expected matches");

    started = performance.now();
    const candidates = pinCandidates(tab, WORKSPACES.slice(0, 50));
    pinMs.push(performance.now() - started);
    if (candidates.length !== 50) throw new Error("pin candidate scoring drifted");
  }

  const fmt = (label: string, values: number[]) => {
    const s = stats(values);
    console.log(`${label}: p50 ${s.p50.toFixed(2)} ms · p95 ${s.p95.toFixed(2)} ms · p99 ${s.p99.toFixed(2)} ms`);
  };

  console.log(`M105 workflow commands bench — ${reps} repetitions`);
  fmt(`switch-workspace rank (5,000 workspaces, "${QUERY}")`, switcherMs);
  fmt("agent-inbox derive + ack filter (300 projects × 3 tabs)", inboxMs);
  fmt('search-sessions rank (5,000 summaries, "login")', sessionsMs);
  fmt("pin-tab candidate scoring (1 tab × 50 repos)", pinMs);
}

void main();
