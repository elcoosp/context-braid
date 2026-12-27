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

/**
 * The `environment` surface the suites drive (M104 T2 added `appearance`):
 * the identity fields mirror `@raycast/api`'s `Environment` interface and
 * `variables` is the mock-only bag the old function-shaped mock served.
 */
export interface MockEnvironment {
  raycastVersion: string;
  extensionName: string;
  entryPointName: string;
  entryPointMode: "no-view" | "view" | "menu-bar";
  assetsPath: string;
  supportPath: string;
  isDevelopment: boolean;
  appearance: "light" | "dark";
  textSize: "medium" | "large";
  theme: "light" | "dark";
  variables: Record<string, string | undefined>;
}

interface MockState extends RecordedCalls {
  preferences: Record<string, unknown>;
  environment: MockEnvironment;
  openShouldFail: boolean;
  launchShouldFail: boolean;
  /** M129 round 3: the next `Clipboard.copy` rejects (the U-001 class). */
  clipboardShouldFail: boolean;
  /** M129 slice 4: every `LocalStorage` write rejects (the U-011 class). */
  storageShouldFail: boolean;
}

const defaultEnvironment: MockEnvironment = {
  raycastVersion: "1.100.0",
  extensionName: "context-braid-raycast",
  entryPointName: "index",
  entryPointMode: "view",
  assetsPath: "/tmp/mock-assets",
  supportPath: "/tmp/mock-support",
  isDevelopment: true,
  appearance: "light",
  textSize: "medium",
  theme: "light",
  variables: {},
};

const state: MockState = {
  toasts: [],
  huds: [],
  opened: [],
  launchedCommands: [],
  preferences: {},
  environment: { ...defaultEnvironment, variables: {} },
  openShouldFail: false,
  launchShouldFail: false,
  clipboardShouldFail: false,
  storageShouldFail: false,
};

/** The `Toast.Style` members the commands use. */
export const Toast = {
  Style: {
    Success: 'success',
    Failure: 'failure',
    Alert: 'alert',
    Animated: 'animated',
  },
  show: async (options: ToastCall): Promise<unknown> => {
    state.toasts.push(options);
    return { id: `toast-${state.toasts.length}`, hide: async () => undefined };
  },
} as const;

/**
 * Opaque color tokens (M101/M102: the cockpit components resolve status
 * colors through the seam; tests only need stable identities).
 */
export const Color = {
  PrimaryText: 'color:primary-text',
  SecondaryText: 'color:secondary-text',
  Red: 'color:red',
  Blue: 'color:blue',
  Green: 'color:green',
  Yellow: 'color:yellow',
  Orange: 'color:orange',
} as const;

/** `Keyboard.Shortcut.Common` tokens used by the cockpit actions. */
export const Keyboard = {
  Shortcut: {
    Common: {
      Copy: { modifiers: ['cmd'], key: 'c' },
      Edit: { modifiers: ['cmd'], key: 'e' },
      SelectAll: { modifiers: ['cmd'], key: 'a' },
    },
  },
} as const;

/** Recorded alert/confirm and clipboard effects. */
const effectState = {
  storageWrites: [] as Array<{ key: string; value: string }>,
  confirmAlerts: [] as { title: string; message?: string; answer: boolean }[],
  clipboardCopies: [] as { content: string; options?: unknown }[],
  confirmAnswer: true,
};

export async function confirmAlert(options: {
  title: string;
  message?: string;
  primaryAction?: unknown;
}): Promise<boolean> {
  effectState.confirmAlerts.push({
    title: options.title,
    message: options.message,
    answer: effectState.confirmAnswer,
  });
  return effectState.confirmAnswer;
}

export const Clipboard = {
  copy: async (content: string, options?: unknown): Promise<void> => {
    if (state.clipboardShouldFail) {
      throw new Error("clipboard write failed in the mock");
    }
    effectState.clipboardCopies.push({ content, options });
  },
};

export function openExtensionPreferences(): void {
  state.opened.push('extension-preferences');
}

export const Alert = {
  ActionStyle: {
    Default: 'default',
    Destructive: 'destructive',
    Cancel: 'cancel',
  },
} as const;

/** All recorded alert/clipboard/storage effects since the last reset. */
export function __recordedEffects(): typeof effectState {
  return {
    storageWrites: [...effectState.storageWrites],
    confirmAlerts: [...effectState.confirmAlerts],
    clipboardCopies: [...effectState.clipboardCopies],
    confirmAnswer: effectState.confirmAnswer,
  };
}

/**
 * Minimal `Icon` catalogue (values are opaque token objects). The explicit
 * members below cover the icon keys the suites assert on; every other
 * member resolves through the memoized fallback so any future icon import
 * keeps working under the mock (M101/M102 component coverage).
 */
const explicitIcons = {
  Globe: { name: 'Globe' },
  Code: { name: 'Code' },
  Circle: { name: 'Circle' },
  Warning: { name: 'Warning' },
} as const;

const iconFallback = new Map<string, { name: string }>();
export const Icon = new Proxy(explicitIcons, {
  get(target, key: string | symbol): unknown {
    if (typeof key !== 'string' || key in target) {
      return target[key as keyof typeof explicitIcons];
    }
    const cached = iconFallback.get(key);
    if (cached) return cached;
    const token = { name: key };
    iconFallback.set(key, token);
    return token;
  },
}) as typeof explicitIcons & Record<string, { name: string }>;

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

/**
 * The mocked `@raycast/api` `environment` object. Mutated in place by
 * `__resetRaycastMock`, so every importer sees the reset values (ESM live
 * bindings on the object reference).
 */
export const environment: MockEnvironment = state.environment;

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
    effectState.storageWrites.push({ key, value });
    if (state.storageShouldFail) {
      throw new Error("mock storage write refused");
    }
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
    environment?: Partial<Omit<MockEnvironment, "variables">> & {
      variables?: Record<string, string | undefined>;
    };
    openShouldFail?: boolean;
    launchShouldFail?: boolean;
    /** M129 slice 4 (U-011): every `LocalStorage` write rejects. */
    storageShouldFail?: boolean;
    clipboardShouldFail?: boolean;
    confirmAnswer?: boolean;
  } = {},
): void {
  state.toasts = [];
  state.huds = [];
  state.opened = [];
  state.launchedCommands = [];
  state.preferences = options.preferences ?? {};
  Object.assign(state.environment, defaultEnvironment);
  state.environment.variables = options.environment?.variables ?? {};
  const { variables: _variables, ...environmentOverrides } = options.environment ?? {};
  const overrides = Object.fromEntries(
    Object.entries(environmentOverrides).filter(([, value]) => value !== undefined),
  );
  Object.assign(state.environment, overrides);
  state.openShouldFail = options.openShouldFail ?? false;
  state.launchShouldFail = options.launchShouldFail ?? false;
  state.clipboardShouldFail = options.clipboardShouldFail ?? false;
  state.storageShouldFail = options.storageShouldFail ?? false;
  effectState.storageWrites = [];
  effectState.confirmAlerts = [];
  effectState.clipboardCopies = [];
  effectState.confirmAnswer = options.confirmAnswer ?? true;
  __resetRenderCounts();
}

// ---------------------------------------------------------------------------
// UI component seam (M101 T4 — snapshot + render-cost harness). The mock
// renders inert `div` stubs carrying the meaningful props as data attributes,
// and records every component invocation so the React render-cost harness can
// count re-renders per component type.
// ---------------------------------------------------------------------------

import {
  createContext,
  createElement,
  useContext,
  type FunctionComponent,
  type ReactNode,
} from 'react';

const renderCounts = new Map<string, number>();

/** Actions recorded on render (M129 round 3): the command-level suites
 * press an action through this registry because the inert DOM stubs cannot
 * dispatch events — `{ name, title, onAction }` per rendered action.
 * `owner` (M159 slice 2) carries the owning component's title through a
 * React context, so a multi-row list can press the SELECTED row's action
 * deterministically instead of guessing a render-pass index. */
interface ActionRecord {
  name: string;
  title?: string;
  owner?: string;
  onAction?: () => void;
}

const actionRegistry: ActionRecord[] = [];

/** The owning component's title (the row's item name on a list), shared
 * down through the mock's rendered element props. */
const MockOwnerContext = createContext<string | undefined>(undefined);

/** Reads the nearest titled ancestor. Outside a React render — the direct
 * `Action({...})` invocation path the mock's own suite drives — there is
 * no hooks dispatcher, and the honest owner is `undefined`. */
function readOwner(): string | undefined {
  try {
    return useContext(MockOwnerContext);
  } catch {
    return undefined;
  }
}

/** Selection handlers recorded on render (M159 slice 2): the command-level
 * suites drive the queue's keyboard navigation through this registry —
 * Raycast invokes `onSelectionChange(id)` when the arrow keys move the
 * selection; the inert DOM stubs cannot dispatch it, so the command's
 * handler is recorded here and the suites call it directly. */
interface SelectionRecord {
  name: string;
  onSelectionChange: (id: string) => void;
}

const selectionRegistry: SelectionRecord[] = [];

/** Resets the per-component invocation counters and both registries. */
export function __resetRenderCounts(): void {
  renderCounts.clear();
  actionRegistry.length = 0;
  selectionRegistry.length = 0;
}

/** Actions rendered since the last reset, in render order. */
export function __recordedActions(): ActionRecord[] {
  return [...actionRegistry];
}

/** Selection handlers rendered since the last reset, in render order. */
export function __recordedSelectionHandlers(): SelectionRecord[] {
  return [...selectionRegistry];
}

/** Invocations per component name since the last reset. */
export function __renderCounts(): Record<string, number> {
  return Object.fromEntries(renderCounts);
}

interface MockProps {
  children?: ReactNode;
  title?: string;
  subtitle?: string | { value: string; tooltip?: string };
  placeholder?: string;
  [key: string]: unknown;
}

function stringifyAttr(value: unknown): string {
  // The M129 round-3 cockpit render pushes element-typed props (the pushed
  // pairing form, detail panes) whose React Fiber nodes are circular —
  // stringify defensively instead of crashing the stub render.
  try {
    return JSON.stringify(value);
  } catch {
    return '[unserializable]';
  }
}

function mockComponent(
  name: string,
  testId: string,
): FunctionComponent<MockProps> {
  const component: FunctionComponent<MockProps> = (props) => {
    renderCounts.set(name, (renderCounts.get(name) ?? 0) + 1);
    const owner = readOwner();
    if (typeof props.onAction === 'function') {
      actionRegistry.push({
        name,
        title: props.title,
        owner,
        onAction: props.onAction as () => void,
      });
    }
    if (typeof props.onSelectionChange === 'function') {
      selectionRegistry.push({
        name,
        onSelectionChange: props.onSelectionChange as (id: string) => void,
      });
    }
    const subtitle =
      typeof props.subtitle === 'string'
        ? props.subtitle
        : props.subtitle?.value;
    const attrs: Record<string, unknown> = {
      'data-testid': testId,
      'data-title': props.title,
    };
    if (subtitle !== undefined) attrs['data-subtitle'] = subtitle;
    for (const key of [
      'value',
      'url',
      'content',
      'path',
      'markdown',
      'text',
      'tooltip',
      'placeholder',
      'color',
      'target',
      // M125: the empty/failure state bodies assert their remedy copy.
      'description',
    ] as const) {
      if (props[key] !== undefined && props[key] !== null) {
        attrs[`data-${key}`] =
          typeof props[key] === 'object'
            ? stringifyAttr(props[key])
            : String(props[key]);
      }
    }
    // Element-typed props (detail, metadata, actions, searchBarAccessory,
    // accessory children) render alongside the children so snapshots and
    // DOM assertions see the whole tree.
    const elementProps = ['detail', 'metadata', 'actions', 'searchBarAccessory']
      .map((key) => props[key] as ReactNode | undefined)
      .filter((el): el is ReactNode => Boolean(el));
    const content =
      elementProps.length > 0
        ? [...elementProps, props.children]
        : [props.children];
    return createElement(
      'div',
      attrs,
      createElement(
        MockOwnerContext.Provider,
        // The nearest titled ancestor wins (the List.Item row); untitled
        // wrappers (ActionPanel, sections) inherit so actions recorded
        // under them still name their row.
        { value: typeof props.title === 'string' ? props.title : owner },
        ...content,
      ),
    );
  };
  component.displayName = name;
  return component;
}

export const List = Object.assign(mockComponent('List', 'raycast-list'), {
  Item: Object.assign(mockComponent('List.Item', 'raycast-list-item'), {
    Detail: Object.assign(
      mockComponent('List.Item.Detail', 'raycast-list-detail'),
      {
        Metadata: Object.assign(
          mockComponent('List.Item.Detail.Metadata', 'raycast-list-metadata'),
          {
            Label: mockComponent(
              'List.Item.Detail.Metadata.Label',
              'raycast-list-metadata-label',
            ),
            TagList: Object.assign(
              mockComponent(
                'List.Item.Detail.Metadata.TagList',
                'raycast-list-metadata-tags',
              ),
              {
                Item: mockComponent(
                  'List.Item.Detail.Metadata.TagList.Item',
                  'raycast-list-metadata-tag',
                ),
              },
            ),
          },
        ),
      },
    ),
  }),
  Section: mockComponent('List.Section', 'raycast-list-section'),
  EmptyView: mockComponent('List.EmptyView', 'raycast-list-empty'),
  Dropdown: Object.assign(
    mockComponent('List.Dropdown', 'raycast-list-dropdown'),
    {
      Item: mockComponent('List.Dropdown.Item', 'raycast-list-dropdown-item'),
    },
  ),
});

export const ActionPanel = Object.assign(
  mockComponent('ActionPanel', 'raycast-action-panel'),
  {
    Section: mockComponent(
      'ActionPanel.Section',
      'raycast-action-panel-section',
    ),
  },
);

export const Action = Object.assign(mockComponent('Action', 'raycast-action'), {
  OpenInBrowser: mockComponent('Action.OpenInBrowser', 'raycast-action-open'),
  CopyToClipboard: mockComponent('Action.CopyToClipboard', 'raycast-action-copy'),
  Push: mockComponent('Action.Push', 'raycast-action-push'),
  ShowInFinder: mockComponent('Action.ShowInFinder', 'raycast-action-show'),
});
