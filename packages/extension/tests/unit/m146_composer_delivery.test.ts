/**
 * M146 — Deliver context to the agent tab (`docs/milestones/M146.md`).
 *
 * The first failing test encodes the milestone's acceptance criterion,
 * quoted for plan-fidelity:
 *
 * > **A1.** On supported platforms, insertion preserves newlines/code
 * > fences and works with 20 k characters.
 * > **A2.** Nothing is sent without the user pressing send (or explicit
 * > "send" option).
 * > **A3.** Unsupported platforms degrade gracefully to clipboard.
 *
 * The engine under test is `src/core/composer_delivery.ts`; the DOM is
 * the real mock-site page (`@context-braid/testkit/mock-sites`) parsed
 * with linkedom — deterministic, no browser, no network (M24).
 */
import { describe, expect, it, vi } from 'vitest';
import { parseHTML } from 'linkedom';
import { buildMockPage, MOCK_COMPOSER_SELECTORS } from '@context-braid/testkit/mock-sites';
import {
  attachComposerFiles,
  composerCapabilityOf,
  deliverContextToComposer,
  resolveComposer,
  type ComposerCapability,
} from '../../src/core/composer_delivery';
import {
  deliverContextFromCommand,
  deliverOutcomeToReport,
} from '../../src/core/deliver_command';

const CAPABILITY: ComposerCapability = {
  input: [MOCK_COMPOSER_SELECTORS.input],
  fileInput: [MOCK_COMPOSER_SELECTORS.fileInput],
};

function mockDocument(): ReturnType<typeof parseHTML>['document'] {
  const page = buildMockPage('zai', 'idle');
  const { document } = parseHTML(page.html);
  return document as unknown as ReturnType<typeof parseHTML>['document'];
}

/** The A1 20 k-character prompt with newlines and a fenced code block. */
function longPrompt(): string {
  const fence = ['```rust', 'fn main() {', '    println!("hi");', '}', '```'].join('\n');
  const paragraph = 'line with newline preservation\nand tabs\ttoo\n';
  let text = '';
  while (text.length < 20_000) {
    text += `${paragraph}${fence}\n`;
  }
  return text.slice(0, 20_000);
}

describe('M146 A1 — insertion preserves newlines, fences and 20 k characters', () => {
  it('delivers the 20 k prompt verbatim', async () => {
    const document = mockDocument();
    const text = longPrompt();
    const outcome = await deliverContextToComposer(document, CAPABILITY, text);
    expect(outcome.kind).toBe('delivered');
    const composer = document.querySelector(MOCK_COMPOSER_SELECTORS.input) as HTMLTextAreaElement | null;
    expect(composer?.value?.length).toBe(20_000);
    // the composer value equals the prompt byte for byte
    expect(composer?.value).toBe(text);
  });

  it('preserves code fences and newlines', async () => {
    const document = mockDocument();
    const text = 'before\n```sh\ncargo test --workspace\n```\nafter';
    await deliverContextToComposer(document, CAPABILITY, text);
    const composer = document.querySelector(MOCK_COMPOSER_SELECTORS.input) as HTMLTextAreaElement | null;
    expect(composer?.value).toBe(text);
    expect(composer?.value?.split('\n').length).toBeGreaterThan(1);
  });

  it('chunks long prompts with progress callbacks (T2)', async () => {
    const document = mockDocument();
    const onProgress = vi.fn();
    const outcome = await deliverContextToComposer(document, CAPABILITY, longPrompt(), {
      chunkChars: 4_000,
      onProgress,
    });
    if (outcome.kind !== 'delivered') {
      throw new Error(`expected delivered, got ${outcome.kind}`);
    }
    expect(outcome.chunks).toBe(5);
    expect(onProgress).toHaveBeenCalledTimes(5);
    expect(onProgress).toHaveBeenLastCalledWith(5, 5);
  });

  it('appends without clobbering an existing draft (T2)', async () => {
    const document = mockDocument();
    const composer = resolveComposer(document, CAPABILITY);
    if (!composer) throw new Error('the mock composer must resolve');
    composer.value = 'draft: ';
    await deliverContextToComposer(document, CAPABILITY, 'continuation');
    expect(composer.value).toBe('draft: continuation');
  });
});

describe('M146 A2 — nothing is sent without the user pressing send', () => {
  it('never clicks the send button and never submits', async () => {
    const document = mockDocument();
    const clicks: Event[] = [];
    const submits: Event[] = [];
    document
      .querySelector(MOCK_COMPOSER_SELECTORS.sendButton)
      ?.addEventListener('click', (event: Event) => clicks.push(event));
    document.addEventListener('submit', (event: Event) => submits.push(event));
    await deliverContextToComposer(document, CAPABILITY, 'the context pack\n```md\ndata\n```');
    // the engine never touches the send button
    expect(clicks).toHaveLength(0);
    // no submit event is dispatched
    expect(submits).toHaveLength(0);
    // The composer holds the text; sending is the user's action.
    const composer = document.querySelector(MOCK_COMPOSER_SELECTORS.input) as HTMLTextAreaElement | null;
    expect(composer?.value?.length).toBeGreaterThan(0);
  });
});

describe('M146 A3 — unsupported platforms degrade to the clipboard', () => {
  const clipboard = { writeText: vi.fn().mockResolvedValue(undefined) };

  it('falls back to the clipboard when no composer resolves', async () => {
    const page = buildMockPage('claude', 'idle');
    const { document } = parseHTML(page.html);
    // The capability targets the mock composer the page does not render:
    // a platform whose real composer is not yet mapped.
    const foreign: ComposerCapability = { input: ['#real-vendor-composer'] };
    const outcome = await deliverContextToComposer(document, foreign, 'context pack', {
      clipboard,
    });
    expect(outcome).toEqual({
      kind: 'clipboard-fallback',
      via: 'clipboard',
      characters: 'context pack'.length,
    });
    expect(clipboard.writeText).toHaveBeenCalledWith('context pack');
  });

  it('honestly reports composer-not-found without a clipboard seam', async () => {
    const document = mockDocument();
    const outcome = await deliverContextToComposer(
      document,
      { input: ['#missing-composer'] },
      'text',
      { clipboard: null },
    );
    expect(outcome.kind).toBe('composer-not-found');
  });
});

describe('M146 T2 — error states', () => {
  it('refuses delivery into a locked composer (turn anchors)', async () => {
    const page = buildMockPage('zai', 'idle');
    const { document } = parseHTML(page.html);
    const chat = document.querySelector('.chat');
    if (!chat) {
      throw new Error('the lock fixture must resolve');
    }
    const lock = document.createElement('div');
    lock.setAttribute('data-slot', 'agent-thinking');
    chat.appendChild(lock);
    const outcome = await deliverContextToComposer(document, CAPABILITY, 'text', {
      composerLockedSelectors: ['[data-slot="agent-thinking"]'],
    });
    expect(outcome.kind).toBe('composer-locked');
    const composer = document.querySelector(MOCK_COMPOSER_SELECTORS.input) as HTMLTextAreaElement | null;
    // a locked composer receives nothing
    expect(composer?.value).toBe('');
  });

  it('surfaces clipboard failures as a typed failure (T2)', async () => {
    const page = buildMockPage('claude', 'idle');
    const { document } = parseHTML(page.html);
    const failing = { writeText: vi.fn().mockRejectedValue(new Error('denied')) };
    const outcome = await deliverContextToComposer(
      document,
      { input: ['#real-vendor-composer'] },
      'text',
      { clipboard: failing },
    );
    expect(outcome).toEqual({ kind: 'failed', reason: 'denied' });
  });
});

describe('M146 T1 — file attachment via DataTransfer where supported', () => {
  it('returns false honestly without a DataTransfer global (deterministic fakes)', () => {
    const document = mockDocument();
    const files = [new File(['payload'], 'report.zip', { type: 'application/zip' })];
    const original = globalThis.DataTransfer;
    // @ts-expect-error — the deterministic-DOM scenario: no DataTransfer.
    delete globalThis.DataTransfer;
    try {
      expect(attachComposerFiles(document, CAPABILITY, files)).toBe(false);
    } finally {
      if (original !== undefined) globalThis.DataTransfer = original;
    }
  });

  it('attaches files through a DataTransfer when the platform provides one', () => {
    const document = mockDocument();
    const changes: Event[] = [];
    const input = document.querySelector(MOCK_COMPOSER_SELECTORS.fileInput);
    input?.addEventListener('change', (event: Event) => changes.push(event));
    class FakeDataTransfer {
      files: File[] = [];
      readonly items = {
        add: (file: File) => {
          this.files.push(file);
        },
      };
    }
    const original = globalThis.DataTransfer;
    globalThis.DataTransfer = FakeDataTransfer as unknown as typeof DataTransfer;
    try {
      const files = [new File(['payload'], 'report.zip', { type: 'application/zip' })];
      const attached = attachComposerFiles(document, CAPABILITY, files);
      expect(attached).toBe(true);
      // the file input hears the bubbling change event
      expect(changes).toHaveLength(1);
      expect(changes[0]?.bubbles).toBe(true);
    } finally {
      if (original !== undefined) {
        globalThis.DataTransfer = original;
      } else {
        // @ts-expect-error — restore the absent global.
        delete globalThis.DataTransfer;
      }
    }
  });
});

describe('M146 — the adapter capability flows through (data-only)', () => {
  it('extracts the composer capability from an adapter manifest', () => {
    const adapter = {
      id: 'zai',
      composer: { input: ['#mock-composer'], fileInput: ['#mock-file-input'] },
    };
    expect(composerCapabilityOf(adapter)).toEqual(CAPABILITY);
    expect(composerCapabilityOf(null)).toBeNull();
    expect(composerCapabilityOf(undefined)).toBeNull();
  });
});

// M146 (`docs/milestones/M146.md`) — the worker's deliver_context push
// consumer (the M182 confirm's extension half): the command → relay mapping
// and the honest outcome → ledger report mapping (INV-15: the daemon
// learns what actually happened, never a fabricated insertion).
describe('M146 — the deliver_context push consumer maps honestly', () => {
  it('maps a well-formed push onto the composer relay', () => {
    const mapped = deliverContextFromCommand({
      action: 'deliver_context',
      tab_id: 7,
      session_id: 'sess-ci-fix',
      text: '## failing CI\n…',
    });
    expect(mapped).toEqual({
      tabId: 7,
      sessionId: 'sess-ci-fix',
      text: '## failing CI\n…',
    });
  });

  it('skips non-deliverable pushes without touching the tab', () => {
    expect(deliverContextFromCommand({ action: 'focus_tab', tab_id: 7, text: 'x' })).toBeNull();
    expect(deliverContextFromCommand({ action: 'deliver_context', tab_id: 0, text: 'x' })).toBeNull();
    expect(deliverContextFromCommand({ action: 'deliver_context', tab_id: 7 })).toBeNull();
    expect(deliverContextFromCommand({ action: 'deliver_context', tab_id: 7, text: '' })).toBeNull();
  });

  it('maps the engine outcomes onto the wire vocabulary', () => {
    expect(deliverOutcomeToReport({ kind: 'delivered', via: 'composer', chunks: 2, characters: 20_000 }, 7, 'sess')).toEqual({
      session_id: 'sess',
      tab_id: 7,
      kind: 'delivered',
    });
    expect(deliverOutcomeToReport({ kind: 'clipboard-fallback', via: 'clipboard', characters: 12 }, 7, 'sess')).toEqual({
      session_id: 'sess',
      tab_id: 7,
      kind: 'clipboard_fallback',
    });
    expect(deliverOutcomeToReport({ kind: 'composer-locked' }, 7, '')).toEqual({
      session_id: '',
      tab_id: 7,
      kind: 'composer_locked',
    });
    expect(deliverOutcomeToReport({ kind: 'failed', reason: 'insert rejected' }, 7, '')).toEqual({
      session_id: '',
      tab_id: 7,
      kind: 'failed',
      reason: 'insert rejected',
    });
  });

  it('reports a missing reply honestly as composer-not-found', () => {
    expect(deliverOutcomeToReport(undefined, 9, 'sess')).toEqual({
      session_id: 'sess',
      tab_id: 9,
      kind: 'composer_not_found',
    });
  });
});
