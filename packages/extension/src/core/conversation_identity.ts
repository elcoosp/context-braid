/**
 * M39 — conversation identity and per-conversation baselines
 * (`docs/milestones/M39.md`).
 *
 * The legacy content script computed its dedup key once from
 * `location.pathname` and captured the ZIP baseline once after 2.6 s, so
 * navigating to an older conversation inside an SPA made all of its ZIPs
 * look new and mass-auto-downloaded them. M39 treats each conversation as
 * an identity:
 *
 * - **T2** baselines live per `(platform, conversation_id)` in
 *   `storage.session`, bounded by an LRU (INV-13), and are re-captured on
 *   first sight of a conversation — *unless* it was created during this
 *   session (an in-session transition to a new id while the agent streams),
 *   in which case there are no historical artifacts and every rendered ZIP
 *   is genuinely new.
 * - **T3** every storage read is schema-validated and legacy
 *   `cb_downloaded_zips:<pathname>` keys migrate into the new per-
 *   conversation entries.
 * - **A3** corrupted storage can never throw in the content script: garbage
 *   payloads parse to `null` and behave as "no baseline yet".
 */

/** Persisted payload shape for one conversation baseline (T2). */
export interface BaselinePayload {
  v: 2;
  keys: string[];
}

/** The async KV seam the baselines persist through (`storage.session`). */
export interface SessionStore {
  get(key: string): Promise<string | null>;
  set(key: string, value: string): Promise<void>;
  remove?(key: string): Promise<void>;
}

export interface ConversationBaselinesOptions {
  /** Persistence seam; the content script passes `storage.session`. */
  store?: SessionStore;
  /** Live conversations kept in memory/persisted (INV-13, default 12). */
  maxConversations?: number;
  /** Downloaded keys remembered per conversation (default 200). */
  maxKeysPerConversation?: number;
}

const KEY_PREFIX = 'cb_baselines:v2:';
export const LEGACY_KEY_PREFIX = 'cb_downloaded_zips:';

/**
 * Schema-validates one persisted payload (T3). Returns `null` for anything
 * that is not exactly `{ v: 2, keys: string[] }` — corrupted storage is
 * data, never an exception (A3), and never followed as instructions
 * (INV-11).
 */
export function parseBaselinePayload(raw: unknown): BaselinePayload | null {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) return null;
  const candidate = raw as Record<string, unknown>;
  if (candidate['v'] !== 2) return null;
  const keys = candidate['keys'];
  if (!Array.isArray(keys)) return null;
  const valid: string[] = [];
  for (const key of keys) {
    if (typeof key === 'string' && key.length > 0 && valid.length < 10_000) {
      valid.push(key);
    }
  }
  return { v: 2, keys: valid };
}

interface ConversationEntry {
  keys: Set<string>;
  /** LRU stamp: bumped on every decide() for the conversation. */
  lastSeen: number;
}

export interface BaselineDecision {
  /** ZIP keys the artifact pipeline should download (exactly once each). */
  newKeys: string[];
  /** True when this was the first sight of the conversation in this tab. */
  firstSight: boolean;
  /** True when the first-sight capture stored a historical baseline. */
  baselineCaptured: boolean;
}

/**
 * Per-conversation ZIP baselines with LRU eviction and `storage.session`
 * persistence. The decision surface is synchronous (the engine emits
 * synchronously); persistence is fire-and-forget with every rejection
 * swallowed (A3).
 */
export class ConversationBaselines {
  private readonly store: SessionStore | null;
  private readonly maxConversations: number;
  private readonly maxKeysPerConversation: number;
  private entries = new Map<string, ConversationEntry>();
  private clockTick = 0;
  private hydrated = new Set<string>();
  private legacyMigrated = false;

  constructor(options: ConversationBaselinesOptions = {}) {
    this.store = options.store ?? null;
    this.maxConversations = Math.max(1, options.maxConversations ?? 12);
    this.maxKeysPerConversation = Math.max(1, options.maxKeysPerConversation ?? 200);
  }

  /** Whether a conversation is already tracked in this tab. */
  has(conversationKey: string): boolean {
    return this.entries.has(conversationKey);
  }

  /** Tracked conversation count (bounded by the LRU cap, INV-13). */
  get size(): number {
    return this.entries.size;
  }

  /**
   * T2 first sight: reads the persisted baseline (schema-validated) so an
   * extension reload inside the same tab session keeps its dedup memory.
   */
  async hydrate(conversationKey: string): Promise<void> {
    if (this.hydrated.has(conversationKey) || !this.store) {
      this.hydrated.add(conversationKey);
      return;
    }
    this.hydrated.add(conversationKey);
    try {
      const raw = await this.store.get(KEY_PREFIX + conversationKey);
      if (raw === null || raw === undefined) return;
      let parsed: unknown;
      try {
        parsed = JSON.parse(raw) as unknown;
      } catch {
        // Corrupted JSON (A3): behave as "no baseline yet", never throw.
        return;
      }
      const payload = parseBaselinePayload(parsed);
      if (!payload) return;
      const existing = this.entries.get(conversationKey);
      const keys = existing?.keys ?? new Set<string>();
      for (const key of payload.keys) keys.add(key);
      this.entries.set(conversationKey, {
        keys,
        lastSeen: existing?.lastSeen ?? (this.clockTick += 1),
      });
    } catch {
      // Storage seam failures degrade to in-memory-only dedup (A3).
    }
  }

  /**
   * The per-tick decision (A1/A2): given the ZIP keys currently rendered for
   * a conversation, return the ones never seen before. `born` marks the
   * in-session creation rule — a conversation created during this session
   * (an id transition while the agent was streaming) has no historical
   * artifacts, so its ZIPs skip the first-sight baseline.
   */
  decide(
    conversationKey: string,
    currentKeys: string[],
    opts: { born?: boolean } = {},
  ): BaselineDecision {
    const existing = this.entries.get(conversationKey);
    const firstSight = !existing;
    if (firstSight) {
      const entry: ConversationEntry = { keys: new Set(), lastSeen: (this.clockTick += 1) };
      if (opts.born === true) {
        // Created during this session: no historical baseline (T2).
        for (const key of currentKeys) entry.keys.add(key);
        this.entries.set(conversationKey, entry);
        this.evictOverflow();
        void this.persist(conversationKey);
        return { newKeys: [...entry.keys], firstSight, baselineCaptured: false };
      }
      // Historical conversation: capture the baseline, download nothing (A1).
      for (const key of currentKeys) entry.keys.add(key);
      this.entries.set(conversationKey, entry);
      this.evictOverflow();
      void this.persist(conversationKey);
      return { newKeys: [], firstSight, baselineCaptured: true };
    }

    existing.lastSeen = (this.clockTick += 1);
    const newKeys: string[] = [];
    for (const key of currentKeys) {
      if (!existing.keys.has(key)) {
        existing.keys.add(key);
        newKeys.push(key);
      }
    }
    this.trimKeys(existing);
    void this.persist(conversationKey);
    return { newKeys, firstSight, baselineCaptured: false };
  }

  /**
   * T3: migrates the legacy `cb_downloaded_zips:<pathname>` sessionStorage
   * keys into the current conversation's baseline, then removes them. Every
   * failure path is swallowed (A3); the legacy payloads were dedup-key
   * lists, so merging them preserves the never-re-download promise.
   */
  migrateLegacyKeys(conversationKey: string, readLegacy: () => Array<{ key: string; keys: string[] }>, removeLegacy: (key: string) => void): void {
    if (this.legacyMigrated) return;
    this.legacyMigrated = true;
    try {
      const merged = this.entries.get(conversationKey)?.keys ?? new Set<string>();
      for (const legacy of readLegacy()) {
        for (const downloaded of legacy.keys) merged.add(downloaded);
        removeLegacy(legacy.key);
      }
      if (merged.size > 0) {
        const existing = this.entries.get(conversationKey);
        this.entries.set(conversationKey, {
          keys: merged,
          lastSeen: existing?.lastSeen ?? (this.clockTick += 1),
        });
        void this.persist(conversationKey);
      }
    } catch {
      // A corrupted legacy entry must never break the content script (A3).
    }
  }

  /** Drops the oldest conversations beyond the LRU cap (INV-13). */
  private evictOverflow(): void {
    while (this.entries.size > this.maxConversations) {
      let oldestKey: string | null = null;
      let oldestSeen = Number.POSITIVE_INFINITY;
      for (const [key, entry] of this.entries) {
        if (entry.lastSeen < oldestSeen) {
          oldestSeen = entry.lastSeen;
          oldestKey = key;
        }
      }
      if (oldestKey === null) break;
      this.entries.delete(oldestKey);
      this.hydrated.delete(oldestKey);
      void this.persistDelete(oldestKey);
    }
  }

  /** Keeps one conversation's remembered keys inside the cap (INV-13). */
  private trimKeys(entry: ConversationEntry): void {
    if (entry.keys.size <= this.maxKeysPerConversation) return;
    const overflow = entry.keys.size - this.maxKeysPerConversation;
    const kept = [...entry.keys].slice(overflow);
    entry.keys = new Set(kept);
  }

  /** Fire-and-forget persistence; rejections are swallowed (A3). */
  private persist(conversationKey: string): void {
    const entry = this.entries.get(conversationKey);
    if (!this.store || !entry) return;
    const payload: BaselinePayload = { v: 2, keys: [...entry.keys] };
    this.store.set(KEY_PREFIX + conversationKey, JSON.stringify(payload)).catch(() => {});
  }

  private persistDelete(conversationKey: string): void {
    if (!this.store?.remove) return;
    this.store.remove(KEY_PREFIX + conversationKey).catch(() => {});
  }
}

/**
 * The content-script conversation key: `(platform, conversation_id)` per the
 * M39 T2 wording, falling back to the pathname when an adapter cannot name
 * the conversation (honest state: unknown is not empty).
 */
export function conversationKey(
  platformId: string | null,
  conversationId: string | null,
  pathname: string,
): string {
  return `${platformId ?? 'unknown'}:${conversationId ?? pathname}`;
}

/** Reads every legacy sessionStorage entry (T3 migration source). */
export function readLegacySessionEntries(
  sessionStorageLike: { getItem(key: string): string | null },
  scanKeys: string[],
): Array<{ key: string; keys: string[] }> {
  const entries: Array<{ key: string; keys: string[] }> = [];
  for (const storageKey of scanKeys) {
    if (!storageKey.startsWith(LEGACY_KEY_PREFIX)) continue;
    try {
      const raw = sessionStorageLike.getItem(storageKey);
      if (raw === null || raw === undefined) continue;
      let parsed: unknown;
      try {
        parsed = JSON.parse(raw) as unknown;
      } catch {
        continue;
      }
      if (!Array.isArray(parsed)) continue;
      const keys = parsed.filter((item): item is string => typeof item === 'string');
      entries.push({ key: storageKey, keys });
    } catch {
      // Unreadable legacy entry: skip it (A3).
    }
  }
  return entries;
}
