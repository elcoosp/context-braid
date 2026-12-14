/**
 * M148 — Response parsing and Apply last response
 * (`docs/milestones/M148.md`): the extension-side extraction engine over
 * the `last_response` adapter capability.
 *
 * The plan lines pinned here (quote for plan-fidelity):
 *
 * > **T1.** Adapter capability `last_response` returning sanitized blocks
 * > `{kind, language, path_hint, text}` only on explicit user action.
 * > **T2.** Normalize path hints and block ordering; mark commands
 * > separately (never executed automatically).
 * > **A1.** For fixtures across all adapters, block extraction matches
 * > ground truth >= 98 %.
 * > **A2.** Extraction runs only when invoked and never stores full
 * > responses unless the user saves an artifact.
 *
 * The engine is a pure function over `(document, capability)` — no
 * storage, no timers, no network (A2's structural half: there is no code
 * path that persists or auto-triggers). The user-action half is pinned by
 * the background-worker wiring test at the bottom of this file.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { parseHTML } from 'linkedom';
import { loadBundledAdapterData } from '@context-braid/adapters/bundled-data';
import {
  MOCK_PLATFORMS,
  buildMockPage,
  type MockPage,
} from '@context-braid/testkit/mock-sites';
import { FakeBrowser, FakeStorageBackend, type FakeNativePort } from '@context-braid/testkit/browser-fake';
import {
  extractLastResponse,
  normalizePathHint,
  LAST_RESPONSE_LIMITS,
  type LastResponseBlock,
  type LastResponseCapability,
  type LastResponseOutcome,
} from '../../src/core/last_response';

const SHARED_LAST_RESPONSE: LastResponseCapability = {
  messages: ['[data-message-author-role="assistant"]'],
  codeBlocks: ['pre code'],
  commandLanguages: ['bash', 'sh'],
};

/** The declared ground truth of the mock `response_thread` state (the
 * same triples the mock-site builder renders into the last assistant
 * message, in DOM order). */
function expectedMockBlocks(platform: string): LastResponseBlock[] {
  return [
    {
      kind: 'code',
      language: 'rust',
      pathHint: 'src/main.rs',
      text: `fn main() { println!("fixture for ${platform}"); }`,
    },
    { kind: 'command', language: 'bash', pathHint: null, text: 'cargo test --all-features' },
    { kind: 'code', language: 'python', pathHint: null, text: 'print("no path hint")' },
  ];
}

describe('M148 T1 — extractLastResponse over the mock-site response thread', () => {
  it.each([...MOCK_PLATFORMS])('%s: adapter-declared selectors read the declared blocks', (platform) => {
    const adapter = loadBundledAdapterData(platform);
    expect(adapter, `${platform} ships a bundled adapter`).not.toBeNull();
    const capability = adapter?.lastResponse;
    expect(capability, `${platform} must declare the lastResponse section`).toBeDefined();

    const page: MockPage = buildMockPage(platform, 'response_thread');
    const { document } = parseHTML(page.html);
    const outcome = extractLastResponse(document as unknown as Document, capability!);
    expect(outcome.kind, `${platform} must extract`).toBe('extracted');
    expect(
      (outcome as { kind: 'extracted'; blocks: LastResponseBlock[] }).blocks,
      `${platform} blocks must match the declared ground truth exactly`,
    ).toEqual(expectedMockBlocks(platform));
  });

  it('the response thread page stays activity-idle while the blocks stay extractable (INV-15)', () => {
    const page = buildMockPage('qwen', 'response_thread');
    const { document } = parseHTML(page.html);
    expect(page.declaredStatus).toBe('idle');
    expect(page.declaredBlocks).toEqual(expectedMockBlocks('qwen'));
    // The page keeps a composer so the fixture corpus conventions hold.
    expect(document.querySelector('#mock-composer')).not.toBeNull();
  });

  it('degrades honestly: no assistant message ⇒ no-response, empty one ⇒ no-blocks', () => {
    const bareHtml = [
      '<!doctype html><html><body><main>',
      '<textarea id="mock-composer"></textarea>',
      '</main></body></html>',
    ].join('\n');
    const { document: noMessage } = parseHTML(bareHtml);
    expect(extractLastResponse(noMessage as unknown as Document, SHARED_LAST_RESPONSE)).toEqual({
      kind: 'no-response',
    });

    const html = [
      '<!doctype html><html><body><main>',
      '<div data-message-author-role="assistant">All done — no code this turn.</div>',
      '</main></body></html>',
    ].join('\n');
    const { document: bare } = parseHTML(html);
    expect(extractLastResponse(bare as unknown as Document, SHARED_LAST_RESPONSE)).toEqual({
      kind: 'no-blocks',
    });
  });

  it('only the LAST assistant message feeds the extraction (last match wins)', () => {
    const html = [
      '<!doctype html><html><body><main>',
      '<div data-message-author-role="assistant"><pre><code class="language-rust">let stale = 1;</code></pre></div>',
      '<div data-message-author-role="assistant"><pre><code class="language-rust">let fresh = 2;</code></pre></div>',
      '</main></body></html>',
    ].join('\n');
    const { document } = parseHTML(html);
    const outcome = extractLastResponse(document as unknown as Document, SHARED_LAST_RESPONSE);
    expect(outcome).toEqual({
      kind: 'extracted',
      blocks: [{ kind: 'code', language: 'rust', pathHint: null, text: 'let fresh = 2;' }],
    });
  });

  it('marks command languages separately and never folds them into code blocks (T2)', () => {
    const html = [
      '<!doctype html><html><body><main>',
      '<div data-message-author-role="assistant">',
      '<pre><code class="language-bash">cargo test</code></pre>',
      '<pre><code class="language-rust">let x = 1;</code></pre>',
      '</div>',
      '</main></body></html>',
    ].join('\n');
    const { document } = parseHTML(html);
    const outcome = extractLastResponse(document as unknown as Document, SHARED_LAST_RESPONSE);
    expect(outcome).toEqual({
      kind: 'extracted',
      blocks: [
        { kind: 'command', language: 'bash', pathHint: null, text: 'cargo test' },
        { kind: 'code', language: 'rust', pathHint: null, text: 'let x = 1;' },
      ],
    });
  });

  it('orders blocks by document position, not selector order (T2 block ordering)', () => {
    const capability: LastResponseCapability = {
      messages: ['[data-message-author-role="assistant"]'],
      // The second selector matches the FIRST block in the DOM.
      codeBlocks: ['pre[data-late] code', 'pre code'],
      commandLanguages: [],
    };
    const html = [
      '<!doctype html><html><body><main>',
      '<div data-message-author-role="assistant">',
      '<pre data-late><code class="language-rust">let late = 2;</code></pre>',
      '<pre><code class="language-rust">let early = 1;</code></pre>',
      '</div>',
      '</main></body></html>',
    ].join('\n');
    const { document } = parseHTML(html);
    const outcome = extractLastResponse(document as unknown as Document, capability);
    expect(outcome).toEqual({
      kind: 'extracted',
      blocks: [
        { kind: 'code', language: 'rust', pathHint: null, text: 'let late = 2;' },
        { kind: 'code', language: 'rust', pathHint: null, text: 'let early = 1;' },
      ],
    });
  });

  it('sanitizes block text: control characters are stripped (INV-11, untrusted DOM is data)', () => {
    const html = [
      '<!doctype html><html><body><main>',
      '<div data-message-author-role="assistant">',
      `<pre><code class="language-rust">let a\u0000b = "x\u{200b}y";</code></pre>`,
      '</div>',
      '</main></body></html>',
    ].join('\n');
    const { document } = parseHTML(html);
    const outcome = extractLastResponse(document as unknown as Document, SHARED_LAST_RESPONSE);
    expect(outcome).toEqual({
      kind: 'extracted',
      blocks: [
        { kind: 'code', language: 'rust', pathHint: null, text: 'let ab = "x\u{200b}y";' },
      ],
    });
  });

  it('drops a block whose text exceeds the per-block cap (bounded, honest — INV-13)', () => {
    const big = 'y'.repeat(LAST_RESPONSE_LIMITS.maxBlockChars + 10);
    const html = [
      '<!doctype html><html><body><main>',
      '<div data-message-author-role="assistant">',
      `<pre><code class="language-rust">${big}</code></pre>`,
      '</div>',
      '</main></body></html>',
    ].join('\n');
    const { document } = parseHTML(html);
    const outcome = extractLastResponse(document as unknown as Document, SHARED_LAST_RESPONSE);
    expect(outcome, 'an oversized-only response degrades to no-blocks').toEqual({
      kind: 'no-blocks',
    });
  });
});

describe('M148 T2 — normalizePathHint mirrors the Rust-side contract', () => {
  it.each([
    ['src/main.rs', 'src/main.rs'],
    ['  src/lib.rs  ', 'src/lib.rs'],
    ['"src/note.md"', 'src/note.md'],
    ['`src/note.md`', 'src/note.md'],
    ['**src/note.md**', 'src/note.md'],
    ['src/note.md:', 'src/note.md'],
    ['crates\\braid\\src\\lib.rs', 'crates/braid/src/lib.rs'],
    ['/etc/passwd', null],
    ['C:\\tmp\\evil.rs', null],
    ['../escape.rs', null],
    ['src/../../escape.rs', null],
    ['', null],
    ['   ', null],
  ])('%s → %s', (raw, expected) => {
    expect(normalizePathHint(raw)).toBe(expected);
  });

  it('a hint longer than the cap is rejected', () => {
    expect(normalizePathHint('a'.repeat(LAST_RESPONSE_LIMITS.maxHintChars + 1))).toBeNull();
  });

  it('the data-path attribute feeds the hint; empty attributes degrade to null', () => {
    const html = [
      '<!doctype html><html><body><main>',
      '<div data-message-author-role="assistant">',
      '<pre data-path=" src/annotated.rs "><code class="language-rust">let annotated = 1;</code></pre>',
      '<pre data-path=""><code class="language-rust">let empty = 2;</code></pre>',
      '<pre data-path="/abs/path.rs"><code class="language-rust">let abs = 3;</code></pre>',
      '</div>',
      '</main></body></html>',
    ].join('\n');
    const { document } = parseHTML(html);
    const outcome = extractLastResponse(document as unknown as Document, SHARED_LAST_RESPONSE);
    expect(outcome).toEqual({
      kind: 'extracted',
      blocks: [
        { kind: 'code', language: 'rust', pathHint: 'src/annotated.rs', text: 'let annotated = 1;' },
        { kind: 'code', language: 'rust', pathHint: null, text: 'let empty = 2;' },
        { kind: 'code', language: 'rust', pathHint: null, text: 'let abs = 3;' },
      ],
    });
  });
});

describe('M148 A2 — extraction runs only when invoked and never stores responses', () => {
  let capturedInit: (() => void) | null = null;

  async function initBackground(backend: FakeStorageBackend): Promise<{ fake: FakeBrowser; port: FakeNativePort }> {
    const fake = new FakeBrowser({ storage: backend });
    (globalThis as unknown as { browser: FakeBrowser }).browser = fake;
    (globalThis as unknown as { defineBackground: (fn: () => void) => void }).defineBackground = (
      fn: () => void,
    ) => {
      capturedInit = fn;
    };
    vi.resetModules();
    await import('../../entrypoints/background/index');
    expect(capturedInit, 'defineBackground captured the init callback').toBeTypeOf('function');
    capturedInit!();
    if (vi.isFakeTimers()) {
      await vi.advanceTimersByTimeAsync(50);
    }
    const port = fake.nativePorts.at(-1) ?? (undefined as unknown as FakeNativePort);
    return { fake, port };
  }

  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('the worker relays an explicit EXTRACT_LAST_RESPONSE and stores nothing', async () => {
    const backend = new FakeStorageBackend();
    const { fake } = await initBackground(backend);

    const outcome: LastResponseOutcome = {
      kind: 'extracted',
      blocks: [{ kind: 'code', language: 'rust', pathHint: 'src/main.rs', text: 'let x = 1;' }],
    };
    let extractionRequests = 0;
    (fake.tabs as { sendMessage: unknown }).sendMessage = (id: number, message: unknown) => {
      expect(id).toBe(7);
      expect((message as { type?: string }).type).toBe('EXTRACT_LAST_RESPONSE');
      extractionRequests += 1;
      return Promise.resolve(outcome);
    };

    const replies = await fake.runtime.onMessage.fire(
      { type: 'EXTRACT_LAST_RESPONSE', tabId: 7 },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    const reply = Array.isArray(replies) ? replies.at(-1) : replies;
    expect(reply).toEqual({ type: 'EXTRACT_LAST_RESPONSE_RESULT', outcome });
    expect(extractionRequests).toBe(1);
    // A2: the extraction never persists anything — the storage backends
    // carry no response payload.
    expect(backend.local.peek('lastResponse')).toBeUndefined();
    expect(backend.session.peek('lastResponse')).toBeUndefined();
  });

  it('routine worker flows never touch the extraction seam (no implicit invocation)', async () => {
    const backend = new FakeStorageBackend();
    const { fake } = await initBackground(backend);

    let extractionRequests = 0;
    (fake.tabs as { sendMessage: unknown }).sendMessage = () => {
      extractionRequests += 1;
      return Promise.resolve({ kind: 'no-response' });
    };

    await fake.runtime.onMessage.fire(
      { type: 'TAB_CONTEXT_UPDATE', url: 'https://chat.z.ai/c/conv1', title: 'Conv 1', status: 'completed', contextSnippet: '', browserName: 'chrome' },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    await vi.advanceTimersByTimeAsync(500);
    await fake.alarms.onAlarm.fire({ name: 'contextbraid-poll-bg-tabs' });
    await vi.advanceTimersByTimeAsync(500);

    expect(extractionRequests, 'no flow may invoke the extraction implicitly').toBe(0);
    expect(backend.local.peek('lastResponse')).toBeUndefined();
    expect(backend.session.peek('lastResponse')).toBeUndefined();
  });

  it('degrades honestly when the content end is unreachable', async () => {
    const backend = new FakeStorageBackend();
    const { fake } = await initBackground(backend);
    (fake.tabs as { sendMessage: unknown }).sendMessage = () =>
      Promise.reject(new Error('Receiving end'));

    const replies = await fake.runtime.onMessage.fire(
      { type: 'EXTRACT_LAST_RESPONSE', tabId: 7 },
      { tab: { id: 7, windowId: 10, openerTabId: null, incognito: false } },
    );
    const reply = Array.isArray(replies) ? replies.at(-1) : replies;
    expect(reply).toEqual({ type: 'EXTRACT_LAST_RESPONSE_RESULT', outcome: { kind: 'no-response' } });
  });
});
