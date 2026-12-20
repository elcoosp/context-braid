/**
 * M26 T3 — the `webextension-polyfill`-shaped browser fake
 * (`docs/milestones/M26.md`): alarms, tabs, webRequest, downloads, storage,
 * windows, scripting and runtime with native-messaging ports, so the
 * background worker runs under vitest with **simulated MV3 service-worker
 * restarts** — a `FakeStorageBackend` handed to two `FakeBrowser` instances
 * stands in for the storage that survives a worker kill.
 *
 * The fake is intentionally small and synchronous in its bookkeeping: event
 * objects record their listeners (and the `filter` passed alongside, so
 * tests can assert the webRequest URL filter is wired), storage areas are
 * plain maps behind promises, and `downloads`/`scripting` record their
 * calls for assertion.
 */

/* The fake mirrors the loosely-typed polyfill surface; `any` at these
 * seams keeps test payloads of every shape type-checkable. */

export type FakeListener = (...args: any[]) => unknown;

/** One browser extension event: add/remove/has plus an awaited fire. */
export class FakeEvent {
  private listeners: Array<{ fn: FakeListener; filter?: any }> = [];
  /** The URL filter the last addListener call passed (webRequest contract). */
  filter?: any;

  addListener(fn: FakeListener, filter?: any): void {
    this.listeners.push({ fn, filter });
    if (filter !== undefined) this.filter = filter;
  }

  removeListener(fn: FakeListener): void {
    this.listeners = this.listeners.filter((entry) => entry.fn !== fn);
  }

  hasListener(fn: FakeListener): boolean {
    return this.listeners.some((entry) => entry.fn === fn);
  }

  /** Fires the event; promise-returning listeners are awaited in order. */
  async fire(...args: any[]): Promise<any[]> {
    const results: any[] = [];
    for (const { fn } of [...this.listeners]) {
      results.push(await fn(...args));
    }
    return results;
  }
}

/** One `storage.<area>`: async polyfill API over a plain record. The area
 * fires its `onChanged` event on every mutation, like the real
 * `storage.<area>.onChanged` (the background worker's M42 settings cache
 * listens on it), so tests drive setting flips through the normal `set`. */
export class FakeStorageArea {
  private data = new Map<string, unknown>();
  readonly onChanged = new FakeEvent();

  constructor(private readonly onChange: () => void = () => undefined) {}

  async get(keys: string | Array<string> | null): Promise<Record<string, unknown>> {
    if (keys === null) {
      return Object.fromEntries(this.data);
    }
    const wanted = Array.isArray(keys) ? keys : [keys];
    const out: Record<string, unknown> = {};
    for (const key of wanted) {
      if (this.data.has(key)) out[key] = this.data.get(key);
    }
    return out;
  }

  async set(items: Record<string, unknown>): Promise<void> {
    const changes: Record<string, { oldValue: unknown; newValue: unknown }> = {};
    for (const [key, value] of Object.entries(items)) {
      changes[key] = { oldValue: this.data.get(key) ?? null, newValue: value };
      this.data.set(key, value);
    }
    this.onChange();
    await this.onChanged.fire(changes, 'local');
  }

  async remove(keys: string | Array<string>): Promise<void> {
    const wanted = Array.isArray(keys) ? keys : [keys];
    const changes: Record<string, { oldValue: unknown; newValue: unknown }> = {};
    for (const key of wanted) {
      changes[key] = { oldValue: this.data.get(key) ?? null, newValue: null };
      this.data.delete(key);
    }
    this.onChange();
    await this.onChanged.fire(changes, 'local');
  }

  async clear(): Promise<void> {
    this.data.clear();
    this.onChange();
    await this.onChanged.fire({}, 'local');
  }

  /** Test seam: mutate the area synchronously before a worker runs. */
  seed(key: string, value: unknown): void {
    this.data.set(key, value);
  }

  /** Test seam: read a value synchronously. */
  peek(key: string): unknown {
    return this.data.get(key);
  }
}

/** The storage a service worker leaves behind when MV3 kills it. One
 * backend survives across `FakeBrowser` instances — the restart seam. */
export class FakeStorageBackend {
  local = new FakeStorageArea();
  session = new FakeStorageArea();
}

export interface FakeNativePort {
  name: string;
  /** Messages the worker posted to the (fake) native host. */
  sent: unknown[];
  postMessage: (message: unknown) => void;
  /** Test seam: the fake daemon replies to the worker. */
  receiveMessage: (message: unknown) => Promise<unknown[]>;
  onMessage: FakeEvent;
  onDisconnect: FakeEvent;
  disconnect: () => void;
}

export interface FakeTab {
  id: number;
  windowId: number;
  url?: string;
  title?: string;
  active?: boolean;
  incognito?: boolean;
  openerTabId?: number | null;
}

export interface FakeWindow {
  id: number;
  state: string;
  left?: number;
  top?: number;
  width?: number;
  height?: number;
  focused?: boolean;
}

function notFound(what: string): Error {
  return new Error(`${what} not found`);
}

/** The polyfill-shaped fake browser. */
export class FakeBrowser {
  readonly storage: { local: FakeStorageArea; session: FakeStorageArea };
  readonly tabs: {
    onUpdated: FakeEvent;
    onActivated: FakeEvent;
    onRemoved: FakeEvent;
    query: (spec: { active?: boolean; windowId?: number }) => Promise<FakeTab[]>;
    get: (id: number) => Promise<FakeTab>;
    update: (id: number, props: Partial<FakeTab>) => Promise<FakeTab>;
    sendMessage: (id: number, message: unknown) => Promise<never>;
  };
  readonly windows: {
    WINDOW_ID_NONE: number;
    onFocusChanged: FakeEvent;
    getAll: (spec: { populate?: boolean }) => Promise<FakeWindow[]>;
    update: (id: number, props: Partial<FakeWindow>) => Promise<FakeWindow>;
  };
  readonly webRequest: {
    onBeforeRequest: FakeEvent;
    onCompleted: FakeEvent;
    onErrorOccurred: FakeEvent;
  };
  readonly downloads: {
    onChanged: FakeEvent;
    download: (options: { url: string; filename?: string; conflictAction?: string; saveAs?: boolean }) => Promise<number>;
    cancel: (id: number) => Promise<void>;
    erase: (spec: Record<string, unknown>) => Promise<void>;
    /** Every download request, in order. */
    calls: Array<{ url: string; options: Record<string, unknown> }>;
    cancelled: number[];
    erased: Array<Record<string, unknown>>;
  };
  readonly scripting: {
    executeScript: (details: {
      target: { tabId: number };
      func?: (...args: unknown[]) => unknown;
      args?: unknown[];
      files?: string[];
    }) => Promise<Array<{ result?: unknown }>>;
    /** Optional override deciding what an injected func "returns". */
    executeScriptImpl: (() => unknown) | null;
    calls: Array<Record<string, unknown>>;
    registerContentScripts: (scripts: Array<{
      id: string;
      matches?: string[];
      js?: string[];
      css?: string[];
      persistAcrossSessions?: boolean;
    }>) => Promise<void>;
    unregisterContentScripts: (filter: { ids?: string[] }) => Promise<void>;
    getRegisteredContentScripts: () => Promise<
      Array<{ id: string; matches: string[]; js?: string[] }>
    >;
    /** Content scripts currently registered, oldest first. */
    registered: Array<{ id: string; matches: string[]; js?: string[] }>;
  };
  /** `browser.permissions` (M44 T1): optional host-permission requests are
   * recorded, `granted` is the test-settable grant list, and `emitRemoved`
   * fires `onRemoved` the way a revoked permission does. */
  readonly permissions: {
    request: (spec: { origins?: string[]; permissions?: string[] }) => Promise<boolean>;
    contains: (spec: { origins?: string[]; permissions?: string[] }) => Promise<boolean>;
    remove: (spec: { origins?: string[]; permissions?: string[] }) => Promise<void>;
    onRemoved: FakeEvent;
    /** Origins granted in tests (starts empty; set per test). */
    granted: string[];
    /** Every request call, in order. */
    calls: Array<{ origins?: string[]; permissions?: string[] }>;
    /** Every remove call, in order. */
    removed: Array<{ origins?: string[]; permissions?: string[] }>;
    /** Test seam: fire `onRemoved` (permission revoked in the browser UI). */
    emitRemoved: () => Promise<unknown[]>;
  };
  readonly alarms: {
    onAlarm: FakeEvent;
    create: (name: string, spec: { periodInMinutes?: number; when?: number }) => void;
    created: Array<{ name: string; periodInMinutes?: number; when?: number }>;
  };
  readonly runtime: {
    /** Deterministic 32-char id pinned in the fake (M52 T2 pairing). */
    id: string;
    onMessage: FakeEvent;
    onInstalled: FakeEvent;
    connectNative: (name: string) => FakeNativePort;
    /** M48 T1: Safari's one-shot native surface (no connectNative there). */
    sendNativeMessage: (
      name: string,
      message: Record<string, unknown>,
    ) => Promise<unknown>;
    getManifest: () => { content_scripts?: Array<{ js?: string[] }> };
    openOptionsPage: () => Promise<void>;
  };
  /** Options-page opens recorded by `openOptionsPage` (M44 T1 prompt). */
  optionsPageOpens = 0;
  /** Live native-messaging ports, oldest first. */
  readonly nativePorts: FakeNativePort[] = [];
  /** One-shot sendNativeMessage payloads, oldest first (M48 T1). */
  readonly nativeMessages: Array<Record<string, unknown>> = [];
  private pendingNative: Array<{
    resolve: (reply: unknown) => void;
    reject: (reason: unknown) => void;
  }> = [];

  private tabDb = new Map<number, FakeTab>();
  private windowDb = new Map<number, FakeWindow>();
  private nextDownloadId = 1;

  constructor({ storage = new FakeStorageBackend() }: { storage?: FakeStorageBackend } = {}) {
    this.storage = { local: storage.local, session: storage.session };

    const tabs = this;
    this.tabs = {
      onUpdated: new FakeEvent(),
      onActivated: new FakeEvent(),
      onRemoved: new FakeEvent(),
      async query(spec) {
        return [...tabs.tabDb.values()].filter(
          (tab) =>
            (spec.active === undefined || Boolean(tab.active) === spec.active) &&
            (spec.windowId === undefined || tab.windowId === spec.windowId),
        );
      },
      async get(id) {
        const tab = tabs.tabDb.get(id);
        if (!tab) throw notFound(`Tab ${id}`);
        return tab;
      },
      async update(id, props) {
        const tab = tabs.tabDb.get(id);
        if (!tab) throw notFound(`Tab ${id}`);
        Object.assign(tab, props);
        if (props.active) {
          for (const other of tabs.tabDb.values()) {
            if (other.id !== id && other.windowId === tab.windowId) other.active = false;
          }
        }
        return tab;
      },
      // No content-script receiver is registered in unit tests, mirroring
      // the real "Receiving end does not exist" rejection the worker retries.
      async sendMessage() {
        throw notFound('Receiving end');
      },
    };

    const windows = this;
    this.windows = {
      WINDOW_ID_NONE: -1,
      onFocusChanged: new FakeEvent(),
      async getAll() {
        return [...windows.windowDb.values()];
      },
      async update(id, props) {
        const win = windows.windowDb.get(id);
        if (!win) throw notFound(`Window ${id}`);
        Object.assign(win, props);
        return win;
      },
    };

    this.webRequest = {
      onBeforeRequest: new FakeEvent(),
      onCompleted: new FakeEvent(),
      onErrorOccurred: new FakeEvent(),
    };

    const downloads = this;
    this.downloads = {
      onChanged: new FakeEvent(),
      calls: [],
      cancelled: [],
      erased: [],
      async download(options) {
        downloads.downloads.calls.push({ url: options.url, options: { ...options } });
        return downloads.nextDownloadId++;
      },
      async cancel(id) {
        downloads.downloads.cancelled.push(id);
      },
      async erase(spec) {
        downloads.downloads.erased.push(spec);
      },
    };

    const scripting = this;
    this.scripting = {
      executeScriptImpl: null,
      calls: [],
      registered: [],
      async executeScript(details) {
        scripting.scripting.calls.push({ ...details });
        if (details.func) {
          const result = scripting.scripting.executeScriptImpl
            ? scripting.scripting.executeScriptImpl()
            : details.func(...(details.args ?? []));
          return [{ result }];
        }
        return [];
      },
      async registerContentScripts(scripts) {
        for (const details of scripts) {
          // Replace-in-place semantics match `scripting` (a duplicate id
          // throws in the real API; the fake replaces the entry).
          const existing = scripting.scripting.registered.findIndex(
            (script) => script.id === details.id,
          );
          const script = {
            id: details.id,
            matches: [...(details.matches ?? [])],
            js: details.js ? [...details.js] : undefined,
          };
          if (existing >= 0) {
            scripting.scripting.registered[existing] = script;
          } else {
            scripting.scripting.registered.push(script);
          }
        }
      },
      async unregisterContentScripts(filter) {
        const ids = filter.ids;
        scripting.scripting.registered = scripting.scripting.registered.filter(
          (script) => (ids ? !ids.includes(script.id) : false),
        );
      },
      async getRegisteredContentScripts() {
        return scripting.scripting.registered.map((script) => ({ ...script }));
      },
    };

    const permissions = this;
    this.permissions = {
      onRemoved: new FakeEvent(),
      granted: [],
      calls: [],
      removed: [],
      async request(spec) {
        permissions.permissions.calls.push({ ...spec });
        const wanted = spec.origins ?? spec.permissions ?? [];
        for (const origin of wanted) {
          if (!permissions.permissions.granted.includes(origin)) {
            permissions.permissions.granted.push(origin);
          }
        }
        return true;
      },
      async contains(spec) {
        const wanted = spec.origins ?? spec.permissions ?? [];
        return wanted.every((origin) =>
          permissions.permissions.granted.includes(origin),
        );
      },
      async remove(spec) {
        permissions.permissions.removed.push({ ...spec });
        const wanted = spec.origins ?? spec.permissions ?? [];
        permissions.permissions.granted = permissions.permissions.granted.filter(
          (origin) => !wanted.includes(origin),
        );
      },
      emitRemoved() {
        return permissions.permissions.onRemoved.fire();
      },
    };

    const alarmCreated: Array<{ name: string; periodInMinutes?: number; when?: number }> = [];
    this.alarms = {
      onAlarm: new FakeEvent(),
      created: alarmCreated,
      create(name, spec) {
        alarmCreated.push({ name, ...spec });
      },
    };

    const runtime = this;
    this.runtime = {
      // Real WebExtensions always expose a 32-character ID; the fake pins a
      // deterministic one so pairing surfaces (M52 T2) can assert on it.
      id: 'a'.repeat(16) + 'b'.repeat(16),
      onMessage: new FakeEvent(),
      onInstalled: new FakeEvent(),
      connectNative(name) {
        const port: FakeNativePort = {
          name,
          sent: [],
          onMessage: new FakeEvent(),
          onDisconnect: new FakeEvent(),
          postMessage(message) {
            port.sent.push(message);
          },
          async receiveMessage(message) {
            return port.onMessage.fire(message);
          },
          disconnect() {
            void port.onDisconnect.fire();
          },
        };
        runtime.nativePorts.push(port);
        return port;
      },
      // M48 T1 (`docs/milestones/M48.md`): Safari's WebKit host has no
      // connectNative port — messages go one-shot through the container
      // handler, and the reply resolves the same call's promise (FIFO
      // pairing, the way sendNativeMessage pairs request→response).
      sendNativeMessage(_name, message) {
        runtime.nativeMessages.push(message);
        return new Promise((resolve, reject) => {
          runtime.pendingNative.push({ resolve, reject });
        });
      },
      getManifest() {
        return { content_scripts: [{ js: ['content-scripts/content.js'] }] };
      },
      async openOptionsPage() {
        runtime.optionsPageOpens += 1;
      },
    };
  }

  /** Test seam: seed a tab into the fake tab database. */
  seedTab(tab: FakeTab): void {
    this.tabDb.set(tab.id, { ...tab });
  }

  /** Test seam: seed a window into the fake window database. */
  seedWindow(win: FakeWindow): void {
    this.windowDb.set(win.id, { ...win });
  }

  /** Test seam: the native host died (worker restarts reconnect afterwards). */
  disconnectNativeHosts(): void {
    for (const port of [...this.nativePorts]) port.disconnect();
  }

  /**
   * Test seam (M48 T1): the container handler answers the oldest pending
   * `sendNativeMessage` call — Safari pairs request→response FIFO.
   */
  receiveNativeMessage(message: unknown): void {
    const pending = this.pendingNative.shift();
    if (!pending) throw new Error('no pending sendNativeMessage call');
    pending.resolve(message);
  }

  /**
   * Test seam (M48 T1): every pending `sendNativeMessage` call rejects —
   * the container being unreachable, the honest failure the link retries.
   */
  failNativeMessages(reason: unknown): void {
    const pending = [...this.pendingNative];
    this.pendingNative = [];
    for (const entry of pending) entry.reject(reason);
  }
}
