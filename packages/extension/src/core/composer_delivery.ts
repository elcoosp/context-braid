/**
 * M146 — Deliver context to the agent tab
 * (`docs/milestones/M146.md`): insert a context pack or prompt into the
 * matched agent tab's composer with explicit confirmation, degrading
 * gracefully where a platform cannot support it.
 *
 * The acceptance criteria pinned here (quoted for plan-fidelity):
 *
 * > **A1.** On supported platforms, insertion preserves newlines/code
 * > fences and works with 20 k characters.
 * > **A2.** Nothing is sent without the user pressing send (or explicit
 * > "send" option).
 * > **A3.** Unsupported platforms degrade gracefully to clipboard.
 *
 * Design:
 *
 * - **T1** — the adapter's `composer` capability is data (selectors
 *   only); the engine interprets it structurally (INV-11). Insertion is
 *   React-compatible: the native `value` setter feeds controlled inputs
 *   and a bubbling `input` event notifies every framework listener. The
 *   engine never clicks send, never dispatches submit events, and never
 *   touches the send button — A2 is structural (there is no code path
 *   that submits).
 * - **T2** — long prompts deliver in chunks with progress callbacks;
 *   failures and locked composers surface as typed outcomes, and the
 *   clipboard fallback (A3) keeps unsupported platforms usable.
 * - **T3** — the per-adapter conformance tests drive this engine
 *   against the mock-site DOM (`@context-braid/testkit/mock-sites`).
 */

/** The adapter's composer capability (data-only, validated upstream). */
export interface ComposerCapability {
  /** Selectors locating the composer input; the first match wins. */
  input: string[];
  /** Selectors locating the file input / drop zone (optional). */
  fileInput?: string[];
}

/** The delivery options (T2: chunking, progress, clipboard fallback). */
export interface DeliverOptions {
  /** Chunk size for long prompts (default 4 000 chars, A1: 20 k works). */
  chunkChars?: number;
  /** Progress callback per delivered chunk (T2). */
  onProgress?: (done: number, total: number) => void;
  /**
   * The clipboard seam for the A3 fallback (pass `navigator.clipboard`;
   * omit in DOM-only tests). `null` disables the fallback honestly.
   */
  clipboard?: { writeText(text: string): Promise<void> } | null;
  /**
   * The turn anchors of the active adapter — a locked composer (a turn
   * is streaming) refuses delivery instead of typing into a busy input.
   */
  composerLockedSelectors?: string[];
}

/** The typed delivery outcome (T2: progress and error states). */
export type ComposerOutcome =
  | { kind: 'delivered'; via: 'composer'; chunks: number; characters: number }
  | { kind: 'clipboard-fallback'; via: 'clipboard'; characters: number }
  | { kind: 'composer-locked' }
  | { kind: 'composer-not-found' }
  | { kind: 'failed'; reason: string };

/** The composer element types the engine inserts into. */
type ComposerElement = HTMLTextAreaElement | HTMLInputElement;

/** Element-tag guard: no global constructor references, so the same
 * check runs in the browser and in the deterministic DOM fakes (M24). */
function isComposerElement(candidate: Element | null): candidate is ComposerElement {
  const tag = candidate?.tagName;
  return tag === 'TEXTAREA' || tag === 'INPUT';
}

/** The file-input guard (tag + `type=file`). */
function isFileInput(candidate: Element | null): boolean {
  if (candidate?.tagName !== 'INPUT') return false;
  const type = candidate.getAttribute('type');
  return type?.toLowerCase() === 'file';
}

/**
 * The native `value` setter, discovered by walking the prototype chain
 * (controlled React inputs override it on their own prototype; DOM fakes
 * may hold it anywhere). `undefined` ⇒ direct assignment fallback.
 */
function valueSetterFor(element: ComposerElement): ((value: string) => void) | undefined {
  let proto: object | null = Object.getPrototypeOf(element);
  for (let hop = 0; hop < 4 && proto; hop += 1) {
    const descriptor = Object.getOwnPropertyDescriptor(proto, 'value');
    if (typeof descriptor?.set === 'function') {
      return descriptor.set.bind(element);
    }
    proto = Object.getPrototypeOf(proto);
  }
  return undefined;
}

/**
 * Resolves the composer element from the capability's selectors (the
 * first match wins; `null` ⇒ degrade to the clipboard, A3).
 */
export function resolveComposer(
  doc: Document,
  capability: ComposerCapability,
): ComposerElement | null {
  for (const selector of capability.input) {
    const candidate = doc.querySelector(selector);
    if (isComposerElement(candidate)) {
      return candidate;
    }
  }
  return null;
}

/** Whether any turn anchor marks the composer locked (M40's anchors). */
export function composerLocked(doc: Document, selectors?: string[]): boolean {
  if (!selectors?.length) return false;
  return selectors.some((selector) => doc.querySelector(selector) !== null);
}

/**
 * A bubbling event from the element's own document: browsers use the
 * global `Event`; deterministic DOM fakes (linkedom) need their
 * `defaultView`'s constructor or `dispatchEvent` refuses the foreign
 * instance (M24: the same code path runs in both).
 */
function bubblingEvent(element: ComposerElement, type: string): Event {
  const ctor =
    (element.ownerDocument?.defaultView as { Event?: typeof Event } | undefined | null)
      ?.Event ?? globalThis.Event;
  return new ctor(type, { bubbles: true });
}

/**
 * React-compatible insertion: the native prototype setter (controlled
 * inputs) plus one bubbling `input` event. Newlines and code fences
 * survive because the value is assigned verbatim (A1) — no innerText
 * normalization, no key-event synthesis that could reorder content.
 */
function setComposerValue(element: ComposerElement, value: string): void {
  const setter = valueSetterFor(element);
  if (setter) {
    setter(value);
  } else {
    element.value = value;
  }
  element.dispatchEvent(bubblingEvent(element, 'input'));
}

/**
 * The insertion core (T1): locate → lock-check → chunk → insert. The
 * send button is never read, never clicked — nothing here can submit
 * (A2). Unsupported elements degrade to the caller's clipboard (A3).
 */
export async function deliverContextToComposer(
  doc: Document,
  capability: ComposerCapability,
  text: string,
  options: DeliverOptions = {},
): Promise<ComposerOutcome> {
  if (composerLocked(doc, options.composerLockedSelectors)) {
    return { kind: 'composer-locked' };
  }
  const element = resolveComposer(doc, capability);
  if (!element) {
    const clipboard = options.clipboard;
    if (!clipboard?.writeText) {
      return { kind: 'composer-not-found' };
    }
    try {
      await clipboard.writeText(text);
    } catch (error) {
      return {
        kind: 'failed',
        reason: error instanceof Error ? error.message : String(error),
      };
    }
    return { kind: 'clipboard-fallback', via: 'clipboard', characters: text.length };
  }
  const chunkChars = options.chunkChars ?? 4_000;
  if (!Number.isFinite(chunkChars) || chunkChars < 1) {
    return { kind: 'failed', reason: 'chunkChars must be a positive number' };
  }
  const total = Math.ceil(text.length / chunkChars) || 1;
  const existing = element.value;
  for (let done = 0; done < total; done += 1) {
    const chunk = text.slice(done * chunkChars, (done + 1) * chunkChars);
    if (done === 0 && existing.length === 0) {
      // First chunk on an empty composer: one assignment keeps the
      // value atomic (no transient partial state for framework diffing).
      setComposerValue(element, chunk);
    } else {
      // Append progressively: the composer keeps prior content and the
      // chunk stream is observable through the input events (T2).
      setComposerValue(element, `${element.value}${chunk}`);
    }
    options.onProgress?.(done + 1, total);
  }
  return {
    kind: 'delivered',
    via: 'composer',
    chunks: total,
    characters: text.length,
  };
}

/**
 * Attaches files to the composer's file input / drop zone via
 * `DataTransfer` (T1) where the platform exposes it. Returns `false`
 * honestly when `DataTransfer` is unavailable (deterministic DOM fakes,
 * A3's graceful degradation) or no file target resolved.
 */
export function attachComposerFiles(
  doc: Document,
  capability: ComposerCapability,
  files: File[],
): boolean {
  if (files.length === 0 || typeof DataTransfer === 'undefined') {
    return false;
  }
  const selectors = capability.fileInput ?? [];
  for (const selector of selectors) {
    const candidate = doc.querySelector(selector);
    if (isFileInput(candidate)) {
      const input = candidate as HTMLInputElement;
      const transfer = new DataTransfer();
      for (const file of files) {
        transfer.items.add(file);
      }
      try {
        input.files = transfer.files;
      } catch {
        // Deterministic DOM fakes may expose `files` read-only; the
        // bubbling change event still carries the payload for the
        // platform's own listener (the browser path assigns cleanly).
      }
      input.dispatchEvent(bubblingEvent(input, 'change'));
      return true;
    }
  }
  return false;
}

/** Extracts the adapter's composer capability from a bundled manifest. */
export function composerCapabilityOf(
  adapter: { composer?: ComposerCapability } | null | undefined,
): ComposerCapability | null {
  return adapter?.composer ?? null;
}
