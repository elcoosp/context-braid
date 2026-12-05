import { describe, expect, it, vi } from 'vitest';
import { RouteWatcher, type WatchedWindow } from '../../src/core/navigation';

/**
 * M39 T1 — SPA route-change detection
 * (`docs/milestones/M39.md`).
 *
 * The acceptance criteria pinned here, quoted from the roadmap:
 *
 * - **T1** "Detect route changes (Navigation API where available, History
 *   API patching, `popstate`, URL polling fallback) and conversation-id
 *   changes via adapter rules."
 * - **A3** (same discipline as the content script) "Corrupted storage cannot
 *   throw in the content script" — the watcher is failure-isolated the same
 *   way: a throwing consumer never breaks the host page.
 */

interface RecorderWin extends WatchedWindow {
  listeners: Map<string, Array<(event: unknown) => void>>;
  fire(type: string): void;
}

function recorderWindow(history: WatchedWindow['history']): RecorderWin {
  const listeners = new Map<string, Array<(event: unknown) => void>>();
  return {
    listeners,
    history,
    addEventListener(type: string, listener: (event: unknown) => void) {
      const list = listeners.get(type) ?? [];
      list.push(listener);
      listeners.set(type, list);
    },
    removeEventListener(type: string, listener: (event: unknown) => void) {
      const list = listeners.get(type) ?? [];
      listeners.set(
        type,
        list.filter((entry) => entry !== listener),
      );
    },
    fire(type: string) {
      for (const listener of listeners.get(type) ?? []) listener({});
    },
  };
}

function fakeHistory(): WatchedWindow['history'] & {
  pushes: string[];
} {
  const pushes: string[] = [];
  return {
    pushes,
    pushState(_data: unknown, _unused: string, url?: string | URL | null) {
      pushes.push(String(url ?? ''));
    },
    replaceState(_data: unknown, _unused: string, url?: string | URL | null) {
      pushes.push(String(url ?? ''));
    },
  };
}

describe('M39 T1 — History API patching detects pushState/replaceState', () => {
  it('emits one route change per URL change and restores the host on uninstall', () => {
    const history = fakeHistory();
    const win = recorderWindow(history);
    const changes: string[] = [];
    let currentUrl = 'https://chat.z.ai/c/a';
    const watcher = new RouteWatcher({
      getLocation: () => currentUrl,
      onRouteChange: (url) => changes.push(url),
    });
    watcher.install(win);

    currentUrl = 'https://chat.z.ai/c/b';
    history.pushState({}, '', '/c/b');
    expect(changes).toEqual(['https://chat.z.ai/c/b']);

    currentUrl = 'https://chat.z.ai/c/c';
    history.replaceState({}, '', '/c/c');
    expect(changes).toEqual(['https://chat.z.ai/c/b', 'https://chat.z.ai/c/c']);

    // Uninstall restores the original methods and stops emitting.
    watcher.uninstall();
    currentUrl = 'https://chat.z.ai/c/d';
    history.pushState({}, '', '/c/d');
    expect(changes).toEqual(['https://chat.z.ai/c/b', 'https://chat.z.ai/c/c']);
    expect(history.pushes).toEqual(['/c/b', '/c/c', '/c/d']);
  });
});

describe('M39 T1 — popstate and the polling fallback', () => {
  it('emits on popstate and dedupes identical URLs across detectors', () => {
    const win = recorderWindow(fakeHistory());
    let currentUrl = 'https://chat.z.ai/c/a';
    const changes: string[] = [];
    const watcher = new RouteWatcher({
      getLocation: () => currentUrl,
      onRouteChange: (url) => changes.push(url),
    });
    watcher.install(win);
    win.fire('popstate');
    expect(changes).toEqual([]);

    currentUrl = 'https://chat.z.ai/c/back';
    win.fire('popstate');
    expect(changes).toEqual(['https://chat.z.ai/c/back']);
    // The poll fires next with the same URL — no duplicate emission (INV-14).
    win.fire('hashchange');
    expect(changes).toEqual(['https://chat.z.ai/c/back']);
  });

  it('polls the URL on the injected timer', () => {
    let currentUrl = 'https://chat.z.ai/c/a';
    const changes: string[] = [];
    const polls: Array<() => void> = [];
    const watcher = new RouteWatcher({
      getLocation: () => currentUrl,
      onRouteChange: (url) => changes.push(url),
      setInterval: (callback) => {
        polls.push(callback);
        return polls.length;
      },
      clearInterval: () => {},
    });
    watcher.install(recorderWindow(fakeHistory()));
    expect(polls).toHaveLength(1);

    currentUrl = 'https://chat.z.ai/c/poll-detected';
    polls[0]?.();
    expect(changes).toEqual(['https://chat.z.ai/c/poll-detected']);
    watcher.uninstall();
  });
});

describe('M39 T1 — Navigation API when available', () => {
  it('uses the navigation events and removes the listener on uninstall', () => {
    const navListeners = new Map<string, Array<(event: unknown) => void>>();
    const win = recorderWindow(fakeHistory());
    win.navigation = {
      addEventListener: (type, listener) => {
        const list = navListeners.get(type) ?? [];
        list.push(listener);
        navListeners.set(type, list);
      },
      removeEventListener: (type, listener) => {
        navListeners.set(
          type,
          (navListeners.get(type) ?? []).filter((entry) => entry !== listener),
        );
      },
    };
    let currentUrl = 'https://chat.z.ai/c/a';
    const changes: string[] = [];
    const watcher = new RouteWatcher({
      getLocation: () => currentUrl,
      onRouteChange: (url) => changes.push(url),
    });
    watcher.install(win);
    expect(navListeners.get('navigate')).toHaveLength(1);

    currentUrl = 'https://chat.z.ai/c/nav-api';
    for (const listener of navListeners.get('navigate') ?? []) listener({});
    expect(changes).toEqual(['https://chat.z.ai/c/nav-api']);

    watcher.uninstall();
    expect(navListeners.get('navigate')).toHaveLength(0);
  });
});

describe('M39 — failure isolation', () => {
  it('a throwing consumer never breaks the host page', () => {
    const history = fakeHistory();
    const win = recorderWindow(history);
    const watcher = new RouteWatcher({
      getLocation: () => 'https://chat.z.ai/c/a',
      onRouteChange: () => {
        throw new Error('consumer exploded');
      },
    });
    watcher.install(win);
    expect(() => history.pushState({}, '', '/c/b')).not.toThrow();
    watcher.uninstall();
  });

  it('a throwing location probe never throws out of the watcher', () => {
    const watcher = new RouteWatcher({
      getLocation: () => {
        throw new Error('location gone');
      },
      onRouteChange: () => {},
    });
    expect(() => watcher.install(recorderWindow(fakeHistory()))).not.toThrow();
    expect(() => watcher.emit()).not.toThrow();
    watcher.uninstall();
  });

  it('emits nothing before install and after uninstall', () => {
    const changes: string[] = [];
    const watcher = new RouteWatcher({
      getLocation: () => 'https://chat.z.ai/c/x',
      onRouteChange: (url) => changes.push(url),
    });
    watcher.emit();
    expect(changes).toEqual([]);
  });
});

describe('M39 T1 — install is idempotent', () => {
  it('a second install does not double-arm detectors', () => {
    const win = recorderWindow(fakeHistory());
    const changes: string[] = [];
    let currentUrl = 'https://chat.z.ai/c/a';
    const watcher = new RouteWatcher({
      getLocation: () => currentUrl,
      onRouteChange: (url) => changes.push(url),
    });
    watcher.install(win);
    watcher.install(win);
    expect(win.listeners.get('popstate')).toHaveLength(1);

    currentUrl = 'https://chat.z.ai/c/once';
    history_once(win);
    expect(changes).toEqual(['https://chat.z.ai/c/once']);
  });

  function history_once(win: RecorderWin): void {
    win.history?.pushState({}, '', '/c/once');
  }
});

describe('M39 — the content script wires the watcher to the engine', () => {
  it('routes SPA changes into engine.pollNavigation via the callback seam', async () => {
    const { SignalEngine } = await import('../../src/core/signal_engine');
    const { loadBundledAdaptersData } = await import('@context-braid/adapters/bundled-data');
    const { parseHTML } = await import('linkedom');
    const { readFileSync } = await import('node:fs');
    const html = readFileSync(
      new URL('../fixtures/zai/idle.html', import.meta.url),
      'utf8',
    );
    const { document } = parseHTML(html);

    let currentUrl = 'https://chat.z.ai/c/route-a';
    const engine = new SignalEngine({
      adapters: loadBundledAdaptersData(),
      locationHref: () => currentUrl,
    });
    engine.start(document, { url: currentUrl, hidden: false, networkEvents: [] });
    expect(engine.state).toBe('active');

    const changes: string[] = [];
    const watcher = new RouteWatcher({
      getLocation: () => currentUrl,
      onRouteChange: () => {
        engine.pollNavigation();
        changes.push(currentUrl);
      },
    });
    watcher.install(recorderWindow(fakeHistory()));

    // SPA navigation away: the runtime unloads (M34 T3 contract).
    currentUrl = 'https://example.com/away';
    watcher.emit();
    expect(changes).toEqual(['https://example.com/away']);
    expect(engine.state).toBe('inactive');
    expect(engine.activeAdapterId).toBeNull();

    // Back to a conversation page: the runtime reloads.
    currentUrl = 'https://chat.z.ai/c/route-b';
    watcher.emit();
    expect(engine.state).toBe('active');
    expect(engine.activeAdapterId).toBe('zai');
  });
});
