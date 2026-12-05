/**
 * M24 T2 — the shared `@raycast/api` mock.
 *
 * Raycast command modules (`jump-alert`, `cycle-project`, `show-logs`,
 * `brandIcons`, …) import their UI surface from `@raycast/api`, which only
 * exists inside the Raycast runtime. This module reimplements exactly the
 * surface the tests need as an in-memory mock that *records every call*,
 * so tests can assert on effects instead of guessing. The Raycast vitest
 * config aliases `@raycast/api` → `@context-braid/testkit/raycast-api`,
 * mirroring the Rust side's `FakePlatform` seam (M2).
 *
 * State is process-global: call `__resetRaycastMock()` in every test's
 * beforeEach (or use it inline) to isolate.
 */

export interface ToastCall {
  style: string;
  title: string;
  message?: string;
}

export interface RecordedCalls {
  toasts: ToastCall[];
  huds: string[];
  opened: string[];
  launchedCommands: { name: string; payload?: unknown }[];
}

interface MockState extends RecordedCalls {
  preferences: Record<string, unknown>;
  environment: Record<string, string | undefined>;
  openShouldFail: boolean;
  launchShouldFail: boolean;
}

const state: MockState = {
  toasts: [],
  huds: [],
  opened: [],
  launchedCommands: [],
  preferences: {},
  environment: {},
  openShouldFail: false,
  launchShouldFail: false,
};

/** The `Toast.Style` members the commands use. */
export const Toast = {
  Style: {
    Success: 'success',
    Failure: 'failure',
    Alert: 'alert',
  },
  show: async (options: ToastCall): Promise<unknown> => {
    state.toasts.push(options);
    return { id: `toast-${state.toasts.length}` };
  },
} as const;

/** Minimal `Icon` catalogue (values are opaque token objects). */
export const Icon = {
  Globe: { name: 'Globe' },
  Code: { name: 'Code' },
  Circle: { name: 'Circle' },
  Warning: { name: 'Warning' },
} as const;

/** `Image.ImageLike` accepts plain string sources in tests. */
export type ImageLike = string | { source: string };

export interface ShowToastOptions {
  style: ToastCall['style'];
  title: string;
  message?: string;
}

export async function showToast(options: ShowToastOptions): Promise<unknown> {
  return Toast.show(options);
}

export async function showHUD(text: string): Promise<void> {
  state.huds.push(text);
}

export async function open(target: string): Promise<void> {
  if (state.openShouldFail) {
    throw new Error(`open failed in the mock for ${target}`);
  }
  state.opened.push(target);
}

export async function launchCommand(
  options: { name: string; payload?: unknown },
): Promise<unknown> {
  if (state.launchShouldFail) {
    throw new Error(`launchCommand failed in the mock for ${options.name}`);
  }
  state.launchedCommands.push(options);
  return undefined;
}

export function environment(): Record<string, string | undefined> {
  return { ...state.environment };
}

export function getPreferenceValues<T = Record<string, unknown>>(): T {
  return state.preferences as T;
}

export const Cache = class {
  private map = new Map<string, string>();
  get(key: string): string | undefined {
    return this.map.get(key);
  }
  set(key: string, value: string): void {
    this.map.set(key, value);
  }
  remove(key: string): void {
    this.map.delete(key);
  }
  clear(): void {
    this.map.clear();
  }
};

const storage = new Map<string, string>();

export const LocalStorage = {
  getItem: (key: string): string | undefined => storage.get(key),
  setItem: (key: string, value: string): void => {
    storage.set(key, value);
  },
  removeItem: (key: string): void => {
    storage.delete(key);
  },
};

/** All recorded effects since the last reset. */
export function __recorded(): RecordedCalls {
  return {
    toasts: [...state.toasts],
    huds: [...state.huds],
    opened: [...state.opened],
    launchedCommands: [...state.launchedCommands],
  };
}

/** Resets every recording and injects test preferences/environment. */
export function __resetRaycastMock(
  options: {
    preferences?: Record<string, unknown>;
    environment?: Record<string, string | undefined>;
    openShouldFail?: boolean;
    launchShouldFail?: boolean;
  } = {},
): void {
  state.toasts = [];
  state.huds = [];
  state.opened = [];
  state.launchedCommands = [];
  state.preferences = options.preferences ?? {};
  state.environment = options.environment ?? {};
  state.openShouldFail = options.openShouldFail ?? false;
  state.launchShouldFail = options.launchShouldFail ?? false;
}
