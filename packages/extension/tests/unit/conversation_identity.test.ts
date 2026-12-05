import { describe, expect, it, vi } from 'vitest';
import {
  ConversationBaselines,
  LEGACY_KEY_PREFIX,
  conversationKey,
  parseBaselinePayload,
  readLegacySessionEntries,
} from '../../src/core/conversation_identity';
import type { SessionStore } from '../../src/core/conversation_identity';

/**
 * M39 — SPA navigation and conversation identity
 * (`docs/milestones/M39.md`).
 *
 * The acceptance criteria pinned here, quoted from the roadmap:
 *
 * - **A1** "Switching to a historical conversation triggers zero downloads
 *   (regression test)."
 * - **A2** "A ZIP produced in the active turn is still downloaded exactly
 *   once."
 * - **A3** "Corrupted storage cannot throw in the content script."
 * - **T2** "Keep baselines per `(platform, conversation_id)` in
 *   `storage.session` with LRU; baseline again on first sight of a
 *   conversation unless it was created during this session."
 * - **T3** "Wrap storage reads with schema validation; migrate legacy keys."
 */

function memoryStore(): SessionStore & { data: Map<string, string> } {
  const data = new Map<string, string>();
  return {
    data,
    async get(key) {
      return data.get(key) ?? null;
    },
    async set(key, value) {
      data.set(key, value);
    },
    async remove(key) {
      data.delete(key);
    },
  };
}

describe('M39 A1 — switching to a historical conversation triggers zero downloads', () => {
  it('captures a baseline on first sight of a historical conversation', async () => {
    const baselines = new ConversationBaselines({ store: memoryStore() });
    await baselines.hydrate('zai:conv-old');

    const first = baselines.decide('zai:conv-old', ['zip-a', 'zip-b']);
    expect(first.firstSight).toBe(true);
    expect(first.baselineCaptured).toBe(true);
    expect(first.newKeys).toEqual([]);

    // Continued ticks on the same conversation stay silent.
    const second = baselines.decide('zai:conv-old', ['zip-a', 'zip-b']);
    expect(second.newKeys).toEqual([]);
  });

  it('never re-downloads when navigating away and back to the same conversation', async () => {
    const baselines = new ConversationBaselines({ store: memoryStore() });
    baselines.decide('zai:conv-a', ['zip-a']);
    // The user wanders to another conversation, then comes back.
    baselines.decide('zai:conv-b', ['zip-b']);
    const back = baselines.decide('zai:conv-a', ['zip-a']);
    expect(back.newKeys).toEqual([]);
  });
});

describe('M39 A2 — a ZIP produced in the active turn downloads exactly once', () => {
  it('downloads immediately for a conversation created during this session', () => {
    const baselines = new ConversationBaselines();
    // The tab saw conversation A first; the agent streams while the user
    // opens a fresh conversation — that new id is "born" in-session.
    baselines.decide('zai:conv-a', ['old-zip']);
    const born = baselines.decide('zai:conv-b', [], { born: true });
    expect(born.baselineCaptured).toBe(false);

    // The active turn's ZIP renders in a later tick: downloaded exactly once.
    const turn = baselines.decide('zai:conv-b', ['turn-zip']);
    expect(turn.newKeys).toEqual(['turn-zip']);
    const again = baselines.decide('zai:conv-b', ['turn-zip']);
    expect(again.newKeys).toEqual([]);
  });

  it('downloads a late-rendering ZIP of a historical conversation exactly once', () => {
    const baselines = new ConversationBaselines();
    baselines.decide('zai:conv-old', ['zip-a']);
    const late = baselines.decide('zai:conv-old', ['zip-a', 'zip-b-lazy']);
    expect(late.newKeys).toEqual(['zip-b-lazy']);
    expect(baselines.decide('zai:conv-old', ['zip-b-lazy']).newKeys).toEqual([]);
  });
});

describe('M39 T2 — baselines per (platform, conversation_id) with LRU', () => {
  it('keys conversations by platform and id, falling back to the pathname', () => {
    expect(conversationKey('zai', 'c-123', '/c/ignored')).toBe('zai:c-123');
    expect(conversationKey(null, null, '/c/456')).toBe('unknown:/c/456');
  });

  it('evicts the least recently used conversation beyond the cap', () => {
    const baselines = new ConversationBaselines({ maxConversations: 2 });
    baselines.decide('zai:a', ['1']);
    baselines.decide('zai:b', ['2']);
    // Touch `a` so `b` becomes the LRU entry.
    baselines.decide('zai:a', ['1']);
    baselines.decide('zai:c', ['3']);
    expect(baselines.size).toBe(2);
    expect(baselines.has('zai:a')).toBe(true);
    expect(baselines.has('zai:b')).toBe(false);
    // The evicted conversation re-baselines when seen again (no downloads).
    const evicted = baselines.decide('zai:b', ['2']);
    expect(evicted.baselineCaptured).toBe(true);
    expect(evicted.newKeys).toEqual([]);
  });

  it('persists baselines to storage.session and rehydrates them', async () => {
    const store = memoryStore();
    const first = new ConversationBaselines({ store });
    first.decide('zai:conv-9', ['zip-1', 'zip-2']);
    // MV3/extension-reload contract: storage.session outlives the context.
    await vi.waitFor(() => expect(store.data.size).toBe(1));
    const raw = [...store.data.values()][0] as string;
    expect(JSON.parse(raw)).toMatchObject({ v: 2, keys: ['zip-1', 'zip-2'] });

    const second = new ConversationBaselines({ store });
    await second.hydrate('zai:conv-9');
    const decision = second.decide('zai:conv-9', ['zip-1', 'zip-2']);
    expect(decision.newKeys).toEqual([]);
  });
});

describe('M39 T3 — schema validation and legacy migration', () => {
  it('rejects malformed payloads as data, not exceptions', () => {
    expect(parseBaselinePayload(null)).toBeNull();
    expect(parseBaselinePayload('nonsense')).toBeNull();
    expect(parseBaselinePayload({ v: 1, keys: [] })).toBeNull();
    expect(parseBaselinePayload({ v: 2, keys: 'nope' })).toBeNull();
    expect(parseBaselinePayload({ v: 2, keys: [1, 'ok', null] })).toMatchObject({
      v: 2,
      keys: ['ok'],
    });
  });

  it('treats corrupted persisted storage as "no baseline yet" without throwing', async () => {
    const store = memoryStore();
    store.data.set('cb_baselines:v2:zai:conv-x', '{ not json at all');
    store.data.set('cb_baselines:v2:zai:conv-y', '{"v":2,"keys":["real-key"]}');

    const corrupted = new ConversationBaselines({ store });
    await corrupted.hydrate('zai:conv-x');
    const decision = corrupted.decide('zai:conv-x', ['zip-a']);
    // The corrupted entry did not suppress the download decision chain: the
    // conversation simply re-baselines (historical → zero downloads).
    expect(decision.baselineCaptured).toBe(true);
    expect(decision.newKeys).toEqual([]);

    const healthy = new ConversationBaselines({ store });
    await healthy.hydrate('zai:conv-y');
    expect(healthy.decide('zai:conv-y', ['real-key']).newKeys).toEqual([]);
  });

  it('migrates legacy cb_downloaded_zips keys into the new baseline', () => {
    const baselines = new ConversationBaselines();
    const removed: string[] = [];
    baselines.migrateLegacyKeys(
      'zai:conv-old',
      () => [{ key: `${LEGACY_KEY_PREFIX}/c/old`, keys: ['legacy-zip'] }],
      (key) => removed.push(key),
    );
    const decision = baselines.decide('zai:conv-old', ['legacy-zip']);
    expect(decision.newKeys).toEqual([]);
    expect(removed).toEqual([`${LEGACY_KEY_PREFIX}/c/old`]);
  });

  it('scans legacy session entries defensively (A3)', () => {
    const entries = readLegacySessionEntries(
      {
        getItem: (key) => (key === `${LEGACY_KEY_PREFIX}/c/1` ? '["k1"]' : 'corrupted{'),
      },
      [`${LEGACY_KEY_PREFIX}/c/1`, `${LEGACY_KEY_PREFIX}/c/2`, 'unrelated'],
    );
    expect(entries).toEqual([{ key: `${LEGACY_KEY_PREFIX}/c/1`, keys: ['k1'] }]);
  });
});
