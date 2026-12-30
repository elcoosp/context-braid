/**
 * M200 fixtures — the deterministic dashboard/session/pack corpus the AI
 * tool suites, the bench and the example share. Shapes mirror the protocol
 * types exactly (`@context-braid/client`); the only state-carrying fields
 * are the catalogue ones the scope matrix serves the `raycast` role.
 */
import type {
  DashboardPayload,
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";

import type { SessionSummary } from "./sessionsSearch";

const NOW_MS = 1_700_000_040_000;

function tab(
  overrides: Partial<TabContextPayload> & { tab_id: number },
): TabContextPayload {
  return {
    browser: "chrome",
    window_id: 7,
    opener_tab_id: null,
    incognito: false,
    url: "https://chat.example.test/c/fixture",
    title: "Fixture conversation title (never surfaces in a reply)",
    context_snippet: "context snippet payload",
    status: "working",
    is_focused: false,
    window_bounds: null,
    updated_at_ms: NOW_MS - 4_000,
    adapter_health: null,
    ...overrides,
  };
}

function project(
  overrides: Partial<ProjectWorkspace> & { repo_name: string },
): ProjectWorkspace {
  return {
    repo_path: `/fixtures/${overrides.repo_name}`,
    git_branch: "main",
    dirty_files: 0,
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
    tabs: [],
    has_alert: false,
    ...overrides,
  };
}

function session(
  overrides: Partial<SessionSummary> & { id: string },
): SessionSummary {
  return {
    kind: "web",
    agent_id: "claude",
    conversation_id: `conv-${overrides.id}`,
    repo: "braid-core",
    title: "Fixture session title (metadata-only surfaces)",
    started_at_ms: NOW_MS - 600_000,
    last_activity_ms: NOW_MS - 30_000,
    status: "live",
    turn_count: 3,
    artifact_count: 0,
    archived: false,
    ...overrides,
  };
}

/** The M200 fixture corpus (imported as `fixtures`). */
export const fixtures = {
  nowMs: NOW_MS,

  /** One repo with a live working tab and a needs-attention alert. */
  attentionProject(): ProjectWorkspace {
    return project({
      repo_name: "braid-core",
      dirty_files: 2,
      has_alert: true,
      tabs: [
        tab({ tab_id: 1, status: "working" }),
        tab({ tab_id: 2, status: "needs_attention", browser: "chromium" }),
      ],
    });
  },

  /** One repo with no tabs and no alert (the editor fallback case). */
  quietProject(): ProjectWorkspace {
    return project({ repo_name: "quiet-repo" });
  },

  /** One muted repo with a live tab (the mute-window honesty case). */
  mutedProject(): ProjectWorkspace {
    return project({
      repo_name: "muted-repo",
      muted_until_ms: NOW_MS + 60 * 60 * 1000,
      tabs: [tab({ tab_id: 3, status: "idle" })],
    });
  },

  /** Three tabs with distinct states (resolution preference cases). */
  multiTabProject(): ProjectWorkspace {
    return project({
      repo_name: "multi-repo",
      tabs: [
        tab({ tab_id: 10, status: "idle" }),
        tab({ tab_id: 11, status: "working", browser: "firefox" }),
        tab({ tab_id: 12, status: "needs_attention", browser: "chromium" }),
      ],
    });
  },

  liveSession(): SessionSummary {
    return session({ id: "s-web-1" });
  },

  staleSession(): SessionSummary {
    return session({
      id: "s-cli-2",
      kind: "cli",
      agent_id: "codex",
      status: "stale",
      last_activity_ms: NOW_MS - 40 * 60 * 1000,
    });
  },

  unknownSession(): SessionSummary {
    return session({
      id: "s-editor-3",
      kind: "editor",
      agent_id: "zed-ai",
      status: "unknown",
      repo: "quiet-repo",
    });
  },

  blindSession(): SessionSummary {
    return session({
      id: "s-web-4",
      status: "blind",
      repo: "quiet-repo",
    });
  },

  /** The `pack.build` result fixture the fake daemon serves. */
  packResult(): {
    content: string;
    sha256: string;
    file_count: number;
    excluded_count: number;
  } {
    return {
      content: "# Context pack — braid-core\n\nBounded fixture pack body.\n",
      sha256:
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
      file_count: 12,
      excluded_count: 2,
    };
  },

  /** The dashboard payload the tool suites mount on the fake daemon. */
  dashboard(): DashboardPayload {
    return {
      projects: [
        fixtures.attentionProject(),
        fixtures.quietProject(),
        fixtures.mutedProject(),
      ],
    };
  },

  /** The session catalogue the tool suites mount on the fake daemon. */
  sessionList(): SessionSummary[] {
    return [
      fixtures.liveSession(),
      fixtures.staleSession(),
      fixtures.unknownSession(),
      fixtures.blindSession(),
    ];
  },
};
