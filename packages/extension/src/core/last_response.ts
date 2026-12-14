/**
 * M148 — Response parsing and Apply last response
 * (`docs/milestones/M148.md`): the extension-side extraction engine over
 * the adapter's `last_response` capability.
 *
 * The plan lines pinned here (quote for plan-fidelity):
 *
 * > **T1.** Adapter capability `last_response` returning sanitized blocks
 * > `{kind, language, path_hint, text}` only on explicit user action.
 * > **T2.** Normalize path hints and block ordering; mark commands
 * > separately (never executed automatically).
 * > **A2.** Extraction runs only when invoked and never stores full
 * > responses unless the user saves an artifact.
 *
 * Design:
 *
 * - **Pure** — a function over `(document, capability)`: no storage, no
 *   timers, no network. The *only* caller is the explicit
 *   `EXTRACT_LAST_RESPONSE` message relay (background → content), which
 *   fires solely on user action (A2's structural half — there is no
 *   code path that invokes this on a probe or an alarm).
 * - **Sanitizing** (INV-11, untrusted DOM is data) — control characters
 *   are stripped, per-block size is bounded (INV-13), path hints are
 *   normalized with the same rules the Rust apply side enforces
 *   (`normalize_entry_path`'s spirit: relative hints only, traversal
 *   refused). The hint stays a *hint*: the applying command re-checks it.
 * - **Commands are data, never actions** (T2) — a block whose language is
 *   in the capability's `commandLanguages` set is reported with
 *   `kind: 'command'` and the downstream apply command refuses to run it.
 */

/** One sanitized block, exactly the wire shape the plan pins:
 * `{kind, language, path_hint, text}`. */
export interface LastResponseBlock {
  /** `code` — file content; `command` — a shell command, never executed. */
  kind: 'code' | 'command';
  /** The fence language token, lower-case, or `null` when undeclared. */
  language: string | null;
  /** The normalized relative path hint, or `null` when unusable. */
  pathHint: string | null;
  /** The sanitized block text (control characters stripped, bounded). */
  text: string;
}

/** The adapter's last-response capability (data-only, validated upstream;
 * mirrors `AdapterLastResponseCapability` in `@context-braid/adapters`). */
export interface LastResponseCapability {
  /** Assistant message containers; the LAST match wins. */
  messages: string[];
  /** Code/command block selectors inside the message. */
  codeBlocks: string[];
  /** Lower-case language tokens that mark a block as a command. */
  commandLanguages?: string[];
}

/** The typed outcome (honest degradation, the M146 composer pattern). */
export type LastResponseOutcome =
  | { kind: 'extracted'; blocks: LastResponseBlock[] }
  | { kind: 'no-response' }
  | { kind: 'no-blocks' }
  | { kind: 'failed'; reason: string };

/** The INV-13 bounds: blocks beyond these caps are dropped, honestly. */
export const LAST_RESPONSE_LIMITS = {
  /** At most 32 blocks per response. */
  maxBlocks: 32,
  /** At most 16 KiB of text per block (oversized blocks are dropped). */
  maxBlockChars: 16_384,
  /** At most 512 chars of path hint (longer hints are rejected). */
  maxHintChars: 512,
} as const;

/** `document.compareDocumentPosition`'s "b follows a" bit — spelled out
 * because deterministic DOM fakes (linkedom) expose no `Node` global. */
const DOCUMENT_POSITION_FOLLOWING = 4;

/** Strips C0/C1 control characters except `\n` and `\t` (INV-11). */
function stripControlCharacters(text: string): string {
  let out = '';
  for (const char of text) {
    const code = char.charCodeAt(0);
    if (code < 32 && code !== 9 && code !== 10) continue;
    if (code >= 127 && code <= 159) continue;
    out += char;
  }
  return out;
}

/**
 * Normalizes a raw path hint (T2) with the same rules the Rust apply
 * side enforces: quotes/decorations stripped, backslashes folded to
 * forward slashes, absolute paths / drive letters / `..` traversal /
 * oversized hints refused. Returns `null` when the hint is unusable —
 * the caller reports a hint-less block rather than guessing.
 */
export function normalizePathHint(raw: string): string | null {
  let hint = stripControlCharacters(raw).trim();
  // Decorations: surrounding quotes, bold markers, trailing colons.
  // A path never legitimately starts or ends with these.
  for (;;) {
    const before = hint;
    hint = hint.replace(/^["'`*]+/, '').replace(/["'`*]+$/, '').replace(/:$/, '');
    if (hint === before) break;
  }
  if (hint.length === 0) return null;
  if (hint.length > LAST_RESPONSE_LIMITS.maxHintChars) return null;
  hint = hint.replaceAll('\\', '/');
  // Absolute paths and Windows drive letters stay hints on no side.
  if (hint.startsWith('/')) return null;
  if (/^[A-Za-z]:/.test(hint)) return null;
  if (hint.split('/').includes('..')) return null;
  return hint;
}

/** Reads the fence language token off a code element (`language-*`
 * classes, then `data-language`/`data-lang`), lower-cased. */
function languageOf(element: Element): string | null {
  for (const className of element.classList ?? []) {
    if (className.startsWith('language-')) {
      return className.slice('language-'.length).toLowerCase();
    }
  }
  for (const attribute of ['data-language', 'data-lang']) {
    const value = element.getAttribute(attribute);
    if (value) return value.trim().toLowerCase();
  }
  return null;
}

/** Reads the raw path hint off the element or its block container
 * (`data-path`, then `data-file`). */
function rawPathHintOf(element: Element): string | null {
  const sources: Array<Element | null> = [element, element.parentElement];
  for (const source of sources) {
    for (const attribute of ['data-path', 'data-file']) {
      const value = source?.getAttribute(attribute);
      if (value !== undefined && value !== null && value !== '') return value;
    }
  }
  return null;
}

/** Sorts elements into document order (T2 block ordering) and drops
 * duplicates across the capability's selectors. */
function orderedUnique(elements: Element[]): Element[] {
  const unique = [...new Set(elements)];
  const sortable = unique.every(
    (element) => typeof element.compareDocumentPosition === 'function',
  );
  if (!sortable) return unique;
  return unique.sort((a, b) => {
    const position = a.compareDocumentPosition(b);
    return position & DOCUMENT_POSITION_FOLLOWING ? -1 : 1;
  });
}

/** The last element in document order across every selector (T1: the
 * most recent assistant message — an older turn never wins). */
function lastInDocumentOrder(elements: Element[]): Element | null {
  if (elements.length === 0) return null;
  const ordered = orderedUnique(elements);
  return ordered.at(-1) ?? null;
}

/**
 * The extraction core (T1/T2): resolve the last assistant message →
 * gather its blocks in document order → sanitize and normalize each one.
 * Honest degradation: no message ⇒ `no-response`, a message without
 * surviving blocks ⇒ `no-blocks`.
 */
export function extractLastResponse(
  doc: Document,
  capability: LastResponseCapability,
): LastResponseOutcome {
  try {
    const candidates: Element[] = [];
    for (const selector of capability.messages) {
      candidates.push(...doc.querySelectorAll(selector));
    }
    const message = lastInDocumentOrder(candidates);
    if (!message) {
      return { kind: 'no-response' };
    }

    const matched: Element[] = [];
    for (const selector of capability.codeBlocks) {
      matched.push(...message.querySelectorAll(selector));
    }
    const commandLanguages = new Set(
      (capability.commandLanguages ?? []).map((token) => token.toLowerCase()),
    );

    const blocks: LastResponseBlock[] = [];
    for (const element of orderedUnique(matched)) {
      const rawText = element.textContent ?? '';
      const text = stripControlCharacters(rawText).trim();
      if (text.length === 0) continue;
      if (text.length > LAST_RESPONSE_LIMITS.maxBlockChars) continue;
      if (blocks.length >= LAST_RESPONSE_LIMITS.maxBlocks) break;
      const language = languageOf(element);
      const kind: LastResponseBlock['kind'] =
        language !== null && commandLanguages.has(language) ? 'command' : 'code';
      const rawHint = rawPathHintOf(element);
      blocks.push({
        kind,
        language,
        pathHint: rawHint === null ? null : normalizePathHint(rawHint),
        text,
      });
    }
    if (blocks.length === 0) {
      return { kind: 'no-blocks' };
    }
    return { kind: 'extracted', blocks };
  } catch (error) {
    return {
      kind: 'failed',
      reason: error instanceof Error ? error.message : String(error),
    };
  }
}

/** Extracts the adapter's last-response capability from a bundled
 * manifest (the composer helper's mirror). */
export function lastResponseCapabilityOf(
  adapter: { lastResponse?: LastResponseCapability } | null | undefined,
): LastResponseCapability | null {
  return adapter?.lastResponse ?? null;
}
