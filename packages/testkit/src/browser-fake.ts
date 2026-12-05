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

/** One `storage.<area>`: async polyfill API over a plain record. */
export class FakeStorageArea {
  private data = new Map<string, unknown>();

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
    for (const [key, value] of Object.entries(items)) this.data.set(key, value);
    this.onChange();
  }

  async remove(keys: string | Array<string>): Promise<void> {
    for (const key of Array.isArray(keys) ? keys : [keys]) this.data.delete(key);
    this.onChange();
  }

  async clear(): Promise<void> {
    this.data.clear();
    this.onChange();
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
  };
  readonly alarms: {
    onAlarm: FakeEvent;
    create: (name: string, spec: { periodInMinutes?: number; when?: number }) => void;
    created: Array<{ name: string; periodInMinutes?: number; when?: number }>;
  };
  readonly runtime: {
    onMessage: FakeEvent;
    onInstalled: FakeEvent;
    connectNative: (name: string) => FakeNativePort;
    getManifest: () => { content_scripts?: Array<{ js?: string[] }> };
  };
  /** Live native-messaging ports, oldest first. */
  readonly nativePorts: FakeNativePort[] = [];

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
      getManifest() {
        return { content_scripts: [{ js: ['content-scripts/content.js'] }] };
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
}
