import { describe, expect, it } from 'vitest';
import { parseHTML } from 'linkedom';
import { extractPageState, MAX_SNIPPET_LEN } from '../../src/core/extractor';

/**
 * M0 H-013: the conversation snippet shared with the local daemon is capped
 * at 256 characters ("Drop code spans / raw prompt beyond the first 256
 * chars by default") so raw prompt content does not leak into dashboard
 * state beyond what is needed.
 */
describe('snippet cap (M0 H-013)', () => {
  it('caps the extracted snippet at 256 characters', () => {
    const longPrompt = 'DELIVER-SHIP-TOML '.repeat(40);
    const { document } = parseHTML(`
      <!doctype html>
      <html>
        <head><title>Agent task</title></head>
        <body>
          <main>
            <div data-user-bubble="true">${longPrompt}</div>
          </main>
        </body>
      </html>
    `);
    const state = extractPageState(document);
    expect(state.contextSnippet.length).toBeLessThanOrEqual(MAX_SNIPPET_LEN);
    expect(MAX_SNIPPET_LEN).toBe(256);
  });

  it('keeps short snippets intact', () => {
    const { document } = parseHTML(`
      <!doctype html>
      <html>
        <head><title>short task title</title></head>
        <body><main></main></body>
      </html>
    `);
    const state = extractPageState(document);
    expect(state.contextSnippet).toBe('short task title');
  });

  it('every status path returns a snippet within the cap', () => {
    const longTitle = 'x'.repeat(300);
    const { document } = parseHTML(`
      <!doctype html>
      <html>
        <head><title>${longTitle}</title></head>
        <body>
          <main>
            <div data-user-bubble="true">${'y'.repeat(300)}</div>
          </main>
        </body>
      </html>
    `);
    for (const rules of [
      { attentionSelectors: [], workingSelectors: [], completedSelectors: [], userPromptSelectors: ['[data-user-bubble="true"]'] },
    ]) {
      const state = extractPageState(document, rules);
      expect(state.contextSnippet.length).toBeLessThanOrEqual(MAX_SNIPPET_LEN);
    }
  });
});
