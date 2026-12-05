/**
 * M33 T2 — the restricted condition expression language: composable,
 * whitelisted atoms only, no arbitrary code (INV-11, decision D-07). This is
 * the whole extension point; there is no eval, no function values, no
 * `Function` construction anywhere in the adapters package.
 */
import { describe, expect, it } from 'vitest';
import { countConditionNodes, conditionDepth, validateCondition } from './expression.ts';

describe('condition expression language (M33 T2)', () => {
  it('accepts every whitelisted atom kind', () => {
    const atoms = [
      { dom: { selector: 'button[aria-label="Stop"]' } },
      { url: { part: 'path', matches: '^/c/' } },
      { title: { contains: 'New chat' } },
      { network: { urlContains: '/api/chat/completions', method: 'POST' } },
      { visibility: { state: 'background' } },
      { text: { selector: '[data-message-author-role="user"]', contains: 'hi' } },
    ];
    for (const atom of atoms) {
      expect(validateCondition(atom), JSON.stringify(atom)).toEqual([]);
    }
  });

  it('accepts nested all/any/not combinators', () => {
    const cond = {
      all: [
        { any: [{ dom: { selector: 'a[href]' } }, { title: { contains: 'x' } }] },
        { not: { visibility: { state: 'hidden' } } },
      ],
    };
    expect(validateCondition(cond)).toEqual([]);
  });

  it('rejects unknown atom kinds and unknown atom fields', () => {
    expect(validateCondition({ eval: '2+2' }).some((i) => i.code === 'unknown-atom')).toBe(true);
    expect(
      validateCondition({ dom: { selector: 'a', script: 'x' } }).some(
        (i) => i.code === 'unknown-field',
      ),
    ).toBe(true);
  });

  it('measures depth and node count for the structural caps', () => {
    const cond = { not: { not: { dom: { selector: 'a' } } } };
    expect(conditionDepth(cond)).toBe(3);
    expect(countConditionNodes(cond)).toBe(3);
  });

  it('rejects empty combinator arrays', () => {
    expect(validateCondition({ all: [] }).some((i) => i.code === 'empty-combinator')).toBe(true);
    expect(validateCondition({ any: [] }).some((i) => i.code === 'empty-combinator')).toBe(true);
  });

  it('rejects selectors that are too broad inside dom atoms (A2 contract shared with lint)', () => {
    expect(validateCondition({ dom: { selector: '*' } }).some((i) => i.code === 'selector-too-broad')).toBe(
      true,
    );
    expect(validateCondition({ dom: { selector: 'div' } }).some((i) => i.code === 'selector-too-broad')).toBe(
      true,
    );
  });

  it('rejects invalid regex in url atoms', () => {
    expect(validateCondition({ url: { matches: '^/c/([a-z+' } }).some((i) => i.code === 'invalid-regex')).toBe(
      true,
    );
  });
});
