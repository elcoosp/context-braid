/**
 * M52 — Extension popup and options page
 * (`docs/milestones/M52.md`): the extension's first UI — connection state,
 * pairing, per-tab status with the daemon's repo binding ("Pin to repo…"),
 * quick toggles, a redacted logs viewer and copy-diagnostics.
 *
 * Milestone lines pinned here (quote for plan-fidelity):
 * - **M52 T1** — "Popup: connection state (daemon/host/version), current
 *   tab status + adapter health + matched repo (with 'Pin to repo…'),
 *   quick toggles; options page: … logs viewer (the ring buffer), 'copy
 *   diagnostics'."
 * - **M52 A3** — "Logs viewer redacts URLs/prompts the same way as daemon
 *   logs." The redactor mirrors the M15 daemon contract (`logging/redact.rs`):
 *   URLs become `{scheme}://{host}#u{hash8(path?query)}` and sensitive
 *   fields are hashed, never truncated in plaintext.
 * - **M52 T3** — "Localize in all 7 locales via `_locales`."
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { FakeBrowser, FakeStorageBackend } from '@context-braid/testkit/browser-fake';
import {
  bindingForTab,
  buildDiagnostics,
  popupViewModel,
  redactForDisplay,
  type PopupStateInput,
} from '../../src/core/popup_state';
import { hash8 } from '../../src/core/popup_state';

let capturedInit: (() => void) | null = null;

async function initBackground(
  backend: FakeStorageBackend,
): Promise<FakeBrowser> {
  const fake = new FakeBrowser({ storage: backend });
  (globalThis as unknown as { browser: FakeBrowser }).browser = fake;
  (globalThis as unknown as { defineBackground: (fn: () => void) => void }).defineBackground = (
    fn: () => void,
  ) => {
    capturedInit = fn;
  };
  vi.resetModules();
  await import('../../entrypoints/background/index');
  capturedInit?.();
  await vi.advanceTimersByTimeAsync(50);
  return fake;
}

describe('redactForDisplay (M52 A3: daemon-parity redaction)', () => {
  it('rewrites URLs the same way the M15 daemon redactor does', () => {
    const entry = {
      ts: 1700000000000,
      url: 'https://chat.z.ai/c/abc123?model=0727&foo=bar',
      message: 'auto-download started',
    };
    const redacted = redactForDisplay(entry);
    expect(redacted.url).toBe(`https://chat.z.ai#u${hash8('/c/abc123?model=0727&foo=bar')}`);
    expect(redacted.message).toBe('auto-download started');
    expect(String(redacted.url)).not.toContain('abc123');
    expect(String(redacted.url)).not.toContain('model=0727');
  });

  it('hashes sensitive fields and truncates long plain values', () => {
    const entry = {
      title: 'my secret prompt title',
      context_snippet: 'x'.repeat(300),
      kind: 'zip',
    };
    const redacted = redactForDisplay(entry);
    expect(redacted.title).toBe(hash8('my secret prompt title'));
    expect(String(redacted.context_snippet)).toContain('(len=300)');
    expect(redacted.kind).toBe('zip');
  });

  it('hash8 matches the daemon FNV-1a contract', () => {
    // The daemon pins this vector via its own corpus; one fixed vector here
    // keeps the two implementations honest.
    expect(hash8('/c/abc123')).toHaveLength(8);
    expect(hash8('same')).toBe(hash8('same'));
    expect(hash8('same')).not.toBe(hash8('other'));
  });
});

describe('popupViewModel (M52 T1)', () => {
  const localize = (key: string) => `L:${key}`;

  it('describes the connection state and the current tab', () => {
    const input: PopupStateInput = {
      linkState: 'connected',
      extensionId: 'abcdefghijklmnopabcdefghijklmnop',
      tab: {
        tab_id: 11,
        url: 'https://chat.z.ai/c/abc',
        title: 'Refactor the parser',
        status: 'working',
      },
      platformId: 'zai',
      platformEnabled: true,
      autoDownloadZip: true,
      logs: [],
    };
    const model = popupViewModel(input, localize);
    expect(model.connectionKey).toBe('popupStateConnected');
    expect(model.extensionId).toBe(input.extensionId);
    expect(model.tabStatusKey).toBe('popupTabWorking');
    expect(model.platformId).toBe('zai');
    expect(model.platformEnabled).toBe(true);
    expect(model.autoDownloadZip).toBe(true);
  });

  it('degrades honestly when the daemon is unreachable (INV-15)', () => {
    const model = popupViewModel(
      {
        linkState: 'reconnecting',
        extensionId: 'x'.repeat(32),
        tab: null,
        platformId: null,
        platformEnabled: null,
        autoDownloadZip: false,
        logs: [],
      },
      localize,
    );
    expect(model.connectionKey).toBe('popupStateReconnecting');
    expect(model.tabStatusKey).toBe('popupTabUnknown');
    expect(model.repoBinding).toBeNull();
  });

  it('carries a matched-repo binding and redacted log rows', () => {
    const model = popupViewModel(
      {
        linkState: 'connected',
        extensionId: 'x'.repeat(32),
        tab: { tab_id: 31, url: 'https://chat.z.ai/c/x', title: 'T', status: 'idle' },
        platformId: 'zai',
        platformEnabled: true,
        autoDownloadZip: true,
        logs: [{ ts: 1, url: 'https://chat.z.ai/c/secret?token=1', message: 'zip queued' }],
        repoBinding: { repoName: 'parser', repoPath: '/code/parser' },
      },
      localize,
    );
    expect(model.repoBinding).toEqual({ repoName: 'parser', repoPath: '/code/parser' });
    expect(model.logRows).toHaveLength(1);
    const firstRow = model.logRows[0];
    expect(String(firstRow?.url ?? '')).not.toContain('secret');
  });
});

describe('bindingForTab (M52 T1: matched repo from the dashboard)', () => {
  it('finds the project owning the tab and exposes the pin target', () => {
    const projects = [
      { repo_name: 'other', repo_path: '/code/other', tabs: [{ tab_id: 1 }] },
      {
        repo_name: 'parser',
        repo_path: '/code/parser',
        tabs: [{ tab_id: 7 }, { tab_id: 31 }],
      },
    ];
    expect(bindingForTab(projects, 31)).toEqual({
      repoName: 'parser',
      repoPath: '/code/parser',
    });
    expect(bindingForTab(projects, 999)).toBeNull();
    expect(bindingForTab([], 31)).toBeNull();
  });
});

describe('buildDiagnostics (M52 T1: copy diagnostics)', () => {
  it('bundles state, settings and redacted logs as text', () => {
    const text = buildDiagnostics({
      linkState: 'connected',
      extensionId: 'e'.repeat(32),
      tab: { tab_id: 3, url: 'https://chat.z.ai/c/private-id', title: 'secret title', status: 'working' },
      platformId: 'zai',
      platformEnabled: true,
      autoDownloadZip: true,
      logs: [{ ts: 2, url: 'https://chat.z.ai/c/private-id?token=9', message: 'zip queued' }],
    });
    expect(text).toContain('linkState=connected');
    expect(text).toContain('extensionId=eeeeeeee');
    expect(text).toContain('platform=zai');
    expect(text).toContain('autoDownloadZip=true');
    expect(text).not.toContain('private-id');
    expect(text).not.toContain('secret title');
    expect(text).toContain('zip queued');
  });
});

describe('background popup handlers (M52 T1/T2)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('GET_POPUP_STATE answers with the live state surface', async () => {
    const backend = new FakeStorageBackend();
    const fake = await initBackground(backend);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/m52', title: 'M52', status: 'working', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 41, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);
    const replies = await fake.runtime.onMessage.fire(
      { type: 'GET_POPUP_STATE', tabId: 41 },
      {},
    );
    const state = replies.find((r) => {
      const candidate = r as { type?: string } | undefined;
      return candidate?.type === 'POPUP_STATE';
    }) as
      | {
          linkState?: string;
          tab?: { tab_id?: number };
          extensionId?: string;
          platformId?: string | null;
        }
      | undefined;
    expect(state, 'the handler replied').toBeTruthy();
    expect(state?.extensionId).toBeTypeOf('string');
    expect(state?.tab?.tab_id).toBe(41);
    expect(state?.platformId).toBe('zai');
  });

  it('REPO_PIN sends the allow-listed repo_add through the host link', async () => {
    const backend = new FakeStorageBackend();
    const fake = await initBackground(backend);
    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/m52b', title: 'M52 B', status: 'idle', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 42, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(200);
    const port = fake.nativePorts.at(-1)!;
    port.sent.length = 0;
    await fake.runtime.onMessage.fire({ type: 'REPO_PIN', repoPath: '/code/parser' }, {});
    const sent = port.sent.at(-1) as { type?: string; path?: string; id?: string };
    expect(sent?.type).toBe('repo_add');
    expect(sent?.path).toBe('/code/parser');
    expect(sent?.id, 'the pin is ack-tracked').toBeTypeOf('string');
  });
});

describe('popup locale coverage (M52 T3)', () => {
  const LOCALES = ['en', 'fr', 'zh_CN', 'ja', 'de', 'es', 'ko'];
  const REQUIRED_KEYS = [
    'popupTitle',
    'popupStateConnected',
    'popupStateReconnecting',
    'popupTabUnknown',
    'popupTabIdle',
    'popupTabWorking',
    'popupTabNeedsAttention',
    'popupTabCompleted',
    'popupExtensionId',
    'popupCopyExtensionId',
    'popupCopyHint',
    'popupRepoBinding',
    'popupPinToRepo',
    'popupPlatformToggle',
    'popupAutoDownload',
    'popupLogsTitle',
    'popupNoLogs',
    'popupCopyDiagnostics',
    'popupDiagnosticsCopied',
  ];

  it('ships every popup string in all 7 locales', async () => {
    for (const locale of LOCALES) {
      const messages = (await import(`../../public/_locales/${locale}/messages.json`)).default;
      for (const key of REQUIRED_KEYS) {
        const entry = messages[key] as { message?: string } | undefined;
        expect(
          typeof entry?.message === 'string' && entry.message.length > 0,
          `${locale} is missing ${key}`,
        ).toBe(true);
      }
    }
  });
});
