/**
 * M39 T1 (`docs/milestones/M34.md`→M39: SPA route-change detection): the
 * content script must re-baseline on in-app navigation, so the runtime needs
 * a reliable, host-safe "the URL changed" signal. This watcher layers four
 * detectors — Navigation API, History API patching, `popstate`/`hashchange`
 * and a URL-polling fallback — behind one debounced callback. Every detector
 * is optional and failure-isolated: the host page never sees an exception
 * (M34 A3 discipline, INV-11).
 *
 * Detectors are layered, not exclusive: the poll keeps working when an SPA
 * bypasses both History and the Navigation API, and the Navigation API fires
 * earliest where it exists. One URL change emits exactly one callback
 * (INV-14: idempotent, no duplicate user-visible effects).
 */

/** The slice of `window` the watcher touches (structural, DOM-free tests). */
export interface WatchedWindow {
  history?: {
    pushState: (data: unknown, unused: string, url?: string | URL | null) => void;
    replaceState: (data: unknown, unused: string, url?: string | URL | null) => void;
  };
  /** Navigation API (Chromium): present behind a feature check. */
  navigation?: {
    addEventListener: (type: string, listener: (event: unknown) => void) => void;
    removeEventListener: (type: string, listener: (event: unknown) => void) => void;
  };
  addEventListener?: (type: string, listener: (event: unknown) => void) => void;
  removeEventListener?: (type: string, listener: (event: unknown) => void) => void;
}

export interface RouteWatcherOptions {
  /** Live URL probe (the content script passes `window.location.href`). */
  getLocation: () => string;
  /** Called at most once per URL change, with the new URL. */
  onRouteChange: (url: string) => void;
  /** Polling fallback period in ms (default 1500, INV-13 bounded). */
  pollIntervalMs?: number;
  /** Injectable timers for deterministic tests. */
  setInterval?: (callback: () => void, ms: number) => unknown;
  clearInterval?: (id: unknown) => void;
}

type HistoryFn = (data: unknown, unused: string, url?: string | URL | null) => void;

interface UninstallState {
  navigationListener: ((event: unknown) => void) | null;
  popstateListener: ((event: unknown) => void) | null;
  hashchangeListener: ((event: unknown) => void) | null;
  originalPushState: HistoryFn | null;
  originalReplaceState: HistoryFn | null;
  pollId: unknown;
}

const DEFAULT_POLL_INTERVAL_MS = 1500;

/**
 * SPA route-change detector. `install()` arms every available detector;
 * `uninstall()` restores the host page exactly (history methods unpatched,
 * listeners removed, poll cleared).
 */
export class RouteWatcher {
  private readonly getLocation: () => string;
  private readonly onRouteChange: (url: string) => void;
  private readonly pollIntervalMs: number;
  private readonly setIntervalImpl: (callback: () => void, ms: number) => unknown;
  private readonly clearIntervalImpl: (id: unknown) => void;
  private lastUrl: string | null = null;
  private win: WatchedWindow | null = null;
  private teardown: UninstallState | null = null;

  constructor(options: RouteWatcherOptions) {
    this.getLocation = options.getLocation;
    this.onRouteChange = options.onRouteChange;
    this.pollIntervalMs = options.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS;
    this.setIntervalImpl = options.setInterval ?? ((callback, ms) => setInterval(callback, ms));
    this.clearIntervalImpl = options.clearInterval ?? ((id) => clearInterval(id as number));
  }

  /** Arms every detector the environment supports. Idempotent per window. */
  install(win: WatchedWindow): void {
    if (this.teardown) return;
    this.win = win;
    this.lastUrl = this.safeLocation();
    const state: UninstallState = {
      navigationListener: null,
      popstateListener: null,
      hashchangeListener: null,
      originalPushState: null,
      originalReplaceState: null,
      pollId: undefined,
    };
    this.teardown = state;

    // T1 detector 1: the Navigation API fires before the history entry moves.
    if (win.navigation && typeof win.navigation.addEventListener === 'function') {
      try {
        const listener = (): void => this.emit();
        win.navigation.addEventListener('navigate', listener);
        state.navigationListener = listener;
      } catch {
        // Older builds: the other detectors cover it.
      }
    }

    // T1 detector 2: History API patching (`pushState`/`replaceState` SPA
    // routers). The wrapper never alters the arguments or return value.
    const history = win.history;
    if (history) {
      try {
        state.originalPushState = history.pushState;
        state.originalReplaceState = history.replaceState;
        history.pushState = (data: unknown, unused: string, url?: string | URL | null): void => {
          (state.originalPushState as HistoryFn).apply(history, [data, unused, url]);
          this.emit();
        };
        history.replaceState = (data: unknown, unused: string, url?: string | URL | null): void => {
          (state.originalReplaceState as HistoryFn).apply(history, [data, unused, url]);
          this.emit();
        };
      } catch {
        state.originalPushState = null;
        state.originalReplaceState = null;
      }
    }

    // T1 detector 3: popstate (back/forward) and hashchange.
    if (typeof win.addEventListener === 'function') {
      try {
        const popstate = (): void => this.emit();
        const hashchange = (): void => this.emit();
        win.addEventListener('popstate', popstate);
        win.addEventListener('hashchange', hashchange);
        state.popstateListener = popstate;
        state.hashchangeListener = hashchange;
      } catch {
        // Poll fallback covers it.
      }
    }

    // T1 detector 4: URL polling fallback — the safety net for SPAs that
    // mutate the address bar through APIs we cannot see.
    try {
      state.pollId = this.setIntervalImpl(() => this.emit(), this.pollIntervalMs);
    } catch {
      state.pollId = undefined;
    }
  }

  /** Restores the host page: history unpatched, listeners gone, poll cleared. */
  uninstall(): void {
    const state = this.teardown;
    if (!state || !this.win) return;
    const history = this.win.history;
    if (history) {
      if (state.originalPushState) {
        try {
          history.pushState = state.originalPushState;
        } catch {
          // Un-restorable (frozen): the page was frozen before us.
        }
      }
      if (state.originalReplaceState) {
        try {
          history.replaceState = state.originalReplaceState;
        } catch {
          // Same as above.
        }
      }
    }
    const remove = this.win.removeEventListener;
    if (typeof remove === 'function') {
      try {
        if (state.navigationListener && this.win.navigation) {
          this.win.navigation.removeEventListener('navigate', state.navigationListener);
        }
        if (state.popstateListener) remove('popstate', state.popstateListener);
        if (state.hashchangeListener) remove('hashchange', state.hashchangeListener);
      } catch {
        // Already gone.
      }
    }
    if (state.pollId !== undefined) this.clearIntervalImpl(state.pollId);
    this.teardown = null;
    this.win = null;
  }

  /** Re-checks the URL and emits on change; shared by every detector. */
  emit(): void {
    if (!this.teardown) return;
    const url = this.safeLocation();
    if (url === null || url === this.lastUrl) return;
    this.lastUrl = url;
    try {
      this.onRouteChange(url);
    } catch {
      // A consumer exception must not break the host page either.
    }
  }

  private safeLocation(): string | null {
    try {
      return this.getLocation() || null;
    } catch {
      return null;
    }
  }
}
