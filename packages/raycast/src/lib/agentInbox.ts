import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";

/**
 * Agent Inbox engine (M105 T1, `docs/milestones/M105.md`): the attention
 * queue with ack. Snooze is the daemon's own `repo.mute` (the command
 * action calls it through the gateway); the ack is a local, per-tab-state
 * record so the *same* tab state stops alerting while a *new* change
 * re-alerts.
 *
 * > **T1.** Implement the four commands with shared components; Agent
 * > Inbox shows an attention queue with ack/snooze.
 *
 * INV-15 (honest state): items derive only from real dashboard state
 * (`needs_attention`, a finished ZIP, or a live project alert). INV-14
 * (idempotent, exactly-once): acknowledging is a pure state write; the
 * same state never surfaces twice.
 */

/** One attention-queue row. */
export interface InboxItem {
  /** Stable per-tab-state identity (`inbox.ack.{browser}:{window}:{tab}:{updated}`). */
  key: string;
  repoName: string;
  browser: string;
  windowId: number;
  tabId: number;
  /** Why the item is queued: help needed, ZIP ready, or a project alert. */
  reason: "needs_attention" | "zip_ready" | "project_alert";
  title: string;
  contextSnippet: string;
  updatedAtMs: number;
}

/** The local ack store; the command wires Raycast `LocalStorage` in. */
export interface InboxAckStore {
  get(key: string): Promise<boolean>;
  set(key: string, value: boolean): Promise<void>;
}

/** In-memory store for tests and the `examples/` demo. */
export class InboxMemoryStore implements InboxAckStore {
  private readonly acked = new Set<string>();
  async get(key: string): Promise<boolean> {
    return this.acked.has(key);
  }
  async set(key: string, value: boolean): Promise<void> {
    if (value) this.acked.add(key);
    else this.acked.delete(key);
  }
}

/** The ack key for one item (per tab-state: INV-14). */
export function ackKey(
  item: Pick<InboxItem, "browser" | "windowId" | "tabId" | "updatedAtMs">,
): string {
  return `inbox.ack.${item.browser}:${item.windowId}:${item.tabId}:${item.updatedAtMs}`;
}

function itemFor(
  repo: ProjectWorkspace,
  tab: TabContextPayload,
  reason: InboxItem["reason"],
): InboxItem {
  return {
    key: ackKey({
      browser: tab.browser,
      windowId: tab.window_id,
      tabId: tab.tab_id,
      updatedAtMs: tab.updated_at_ms,
    }),
    repoName: repo.repo_name,
    browser: tab.browser,
    windowId: tab.window_id,
    tabId: tab.tab_id,
    reason,
    title: tab.title,
    contextSnippet: tab.context_snippet,
    updatedAtMs: tab.updated_at_ms,
  };
}

/**
 * Derives the attention queue from the dashboard snapshot. One item per
 * alerting tab (deduplicated by tab-state identity), deterministic order:
 * repo name, then tab id.
 */
export function inboxItems(
  projects: ProjectWorkspace[],
  nowMs: number,
): InboxItem[] {
  void nowMs;
  const items: InboxItem[] = [];
  const seen = new Set<string>();
  for (const repo of projects) {
    for (const tab of repo.tabs ?? []) {
      const reason: InboxItem["reason"] | null =
        tab.status === "needs_attention"
          ? "needs_attention"
          : tab.status === "completed"
            ? "zip_ready"
            : repo.has_alert
              ? "project_alert"
              : null;
      if (reason === null) continue;
      const item = itemFor(repo, tab, reason);
      if (seen.has(item.key)) continue;
      seen.add(item.key);
      items.push(item);
    }
  }
  return items.sort(
    (a, b) =>
      a.repoName.localeCompare(b.repoName) ||
      a.tabId - b.tabId ||
      a.updatedAtMs - b.updatedAtMs,
  );
}

/** Whether this exact tab-state was acknowledged. */
export function isAcknowledged(
  store: InboxAckStore,
  item: InboxItem,
): Promise<boolean> {
  return store.get(ackKey(item));
}

/** Records the ack for one tab-state (INV-14: idempotent). */
export async function acknowledge(
  store: InboxAckStore,
  item: InboxItem,
  nowMs: number,
): Promise<void> {
  void nowMs;
  await store.set(ackKey(item), true);
}

/** Clears an ack (undo path; the item resurfaces). */
export async function unacknowledge(
  store: InboxAckStore,
  item: InboxItem,
): Promise<void> {
  await store.set(ackKey(item), false);
}

/** The queue the user sees: derived items minus acknowledged ones. */
export async function pendingInbox(
  projects: ProjectWorkspace[],
  store: InboxAckStore,
  nowMs: number,
): Promise<InboxItem[]> {
  const items = inboxItems(projects, nowMs);
  const results: InboxItem[] = [];
  for (const item of items) {
    if (!(await isAcknowledged(store, item))) results.push(item);
  }
  return results;
}
