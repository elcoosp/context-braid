/**
 * The restricted condition expression language (M33 T2): composable,
 * whitelisted atoms with structural caps. There is deliberately no evaluator
 * here — the M34 runtime interprets conditions; this module only *validates*
 * them so nothing unlisted can ever reach a runtime (INV-11: adapters are
 * data, never code).
 */
import type { Condition, ValidationIssue } from './types.ts';

/** Structural caps (mirrored by `schema/adapter.v1.json`). */
export const MAX_CONDITION_DEPTH = 8;
export const MAX_CONDITION_NODES = 64;
export const MAX_SELECTOR_LENGTH = 300;
export const MAX_PATTERN_LENGTH = 200;

/** Element-selector parts that are too broad to be safe (M33 A2). */
const BARE_TAG = /^[a-zA-Z][a-zA-Z0-9-]*$/;

/**
 * Whether one CSS selector is too broad to ship: universal selectors, bare
 * element selectors (`div`, `span`) and universal tail segments (`div > *`).
 * Comma lists are checked part by part.
 */
export function tooBroadSelectors(selector: string): string[] {
  const broad: string[] = [];
  for (const part of selector.split(',')) {
    const trimmed = part.trim();
    if (trimmed.length === 0) {
      continue;
    }
    const segments = trimmed.split(/[ >+~]+/);
    const universal = segments.some((segment) => segment === '*');
    if (trimmed === '*' || universal || BARE_TAG.test(trimmed)) {
      broad.push(trimmed);
    }
  }
  return broad;
}

type Issue = (path: string, code: string, message: string) => ValidationIssue;

const issue: Issue = (path, code, message) => ({ path, code, message });

function compileRegex(path: string, pattern: string): ValidationIssue[] {
  if (pattern.length > MAX_PATTERN_LENGTH) {
    return [issue(path, 'pattern-too-long', `pattern exceeds ${MAX_PATTERN_LENGTH} chars`)];
  }
  try {
    new RegExp(pattern);
  } catch {
    return [issue(path, 'invalid-regex', `pattern is not a valid regular expression: ${pattern}`)];
  }
  return [];
}

function checkSelector(path: string, selector: string): ValidationIssue[] {
  const issues: ValidationIssue[] = [];
  if (selector.length > MAX_SELECTOR_LENGTH) {
    issues.push(issue(path, 'selector-too-long', `selector exceeds ${MAX_SELECTOR_LENGTH} chars`));
  }
  for (const broad of tooBroadSelectors(selector)) {
    issues.push(
      issue(path, 'selector-too-broad', `selector "${broad}" is too broad (M33 A2)`),
    );
  }
  return issues;
}

/**
 * Depth of a condition tree (combinators and atoms each count one level).
 */
export function conditionDepth(node: Condition): number {
  if ('all' in node) {
    return 1 + Math.max(0, ...node.all.map(conditionDepth));
  }
  if ('any' in node) {
    return 1 + Math.max(0, ...node.any.map(conditionDepth));
  }
  if ('not' in node) {
    return 1 + conditionDepth(node.not);
  }
  return 1;
}

/** Total number of nodes in a condition tree. */
export function countConditionNodes(node: Condition): number {
  if ('all' in node) {
    return 1 + node.all.reduce((sum, child) => sum + countConditionNodes(child), 0);
  }
  if ('any' in node) {
    return 1 + node.any.reduce((sum, child) => sum + countConditionNodes(child), 0);
  }
  if ('not' in node) {
    return 1 + countConditionNodes(node.not);
  }
  return 1;
}

/**
 * Validates one condition subtree against the v1 atom whitelist, the
 * structural caps and the A2 broad-selector rule.
 */
export function validateCondition(
  node: unknown,
  path = 'when',
): ValidationIssue[] {
  const issues: ValidationIssue[] = [];
  issues.push(...validateConditionShallow(node, path, 1));
  return issues;
}

function validateConditionShallow(
  node: unknown,
  path: string,
  depth: number,
): ValidationIssue[] {
  const issues: ValidationIssue[] = [];
  if (depth > MAX_CONDITION_DEPTH) {
    return [issue(path, 'expression-too-deep', `condition exceeds depth ${MAX_CONDITION_DEPTH}`)];
  }
  if (typeof node !== 'object' || node === null || Array.isArray(node)) {
    return [issue(path, 'invalid-condition', 'condition must be an object')];
  }
  const keys = Object.keys(node as Record<string, unknown>);
  if (keys.length !== 1) {
    return [
      issue(
        path,
        'invalid-condition',
        `condition must have exactly one key, found: ${keys.join(', ') || '(none)'}`,
      ),
    ];
  }
  const kind = keys[0];
  switch (kind) {
    case 'all':
    case 'any': {
      const children = (node as Record<string, unknown>)[kind];
      if (!Array.isArray(children) || children.length === 0) {
        return [issue(`${path}.${kind}`, 'empty-combinator', `${kind} requires children`)];
      }
      for (const [index, child] of children.entries()) {
        issues.push(...validateConditionShallow(child, `${path}.${kind}[${index}]`, depth + 1));
      }
      return issues;
    }
    case 'not': {
      const child = (node as Record<string, unknown>)['not'];
      issues.push(...validateConditionShallow(child, `${path}.not`, depth + 1));
      return issues;
    }
    case 'dom': {
      const atom = (node as Record<string, unknown>)['dom'];
      const atomIssues = atomFields(atom, ['selector', 'state'], `${path}.dom`);
      issues.push(...atomIssues.issues);
      const selector = atomIssues.fields['selector'];
      if (typeof selector === 'string') {
        issues.push(...checkSelector(`${path}.dom.selector`, selector));
      }
      const state = atomIssues.fields['state'];
      if (state !== undefined && state !== 'exists' && state !== 'visible' && state !== 'missing') {
        issues.push(issue(`${path}.dom.state`, 'invalid-state', `unknown dom state: ${String(state)}`));
      }
      return issues;
    }
    case 'url': {
      const atom = (node as Record<string, unknown>)['url'];
      const atomIssues = atomFields(atom, ['part', 'matches'], `${path}.url`);
      issues.push(...atomIssues.issues);
      const matches = atomIssues.fields['matches'];
      if (typeof matches === 'string') {
        issues.push(...compileRegex(`${path}.url.matches`, matches));
      }
      const part = atomIssues.fields['part'];
      if (part !== undefined && part !== 'href' && part !== 'host' && part !== 'path') {
        issues.push(issue(`${path}.url.part`, 'invalid-part', `unknown url part: ${String(part)}`));
      }
      return issues;
    }
    case 'title': {
      const atom = (node as Record<string, unknown>)['title'];
      const atomIssues = atomFields(atom, ['contains'], `${path}.title`);
      issues.push(...atomIssues.issues);
      return issues;
    }
    case 'network': {
      const atom = (node as Record<string, unknown>)['network'];
      const atomIssues = atomFields(atom, ['urlContains', 'method'], `${path}.network`);
      issues.push(...atomIssues.issues);
      const method = atomIssues.fields['method'];
      if (method !== undefined && method !== 'GET' && method !== 'POST') {
        issues.push(issue(`${path}.network.method`, 'invalid-method', `unknown method: ${String(method)}`));
      }
      return issues;
    }
    case 'visibility': {
      const atom = (node as Record<string, unknown>)['visibility'];
      const atomIssues = atomFields(atom, ['state'], `${path}.visibility`);
      issues.push(...atomIssues.issues);
      const state = atomIssues.fields['state'];
      if (
        state !== undefined &&
        state !== 'hidden' &&
        state !== 'background' &&
        state !== 'visible'
      ) {
        issues.push(
          issue(`${path}.visibility.state`, 'invalid-state', `unknown visibility: ${String(state)}`),
        );
      }
      return issues;
    }
    case 'text': {
      const atom = (node as Record<string, unknown>)['text'];
      const atomIssues = atomFields(atom, ['selector', 'contains'], `${path}.text`);
      issues.push(...atomIssues.issues);
      const selector = atomIssues.fields['selector'];
      if (typeof selector === 'string') {
        issues.push(...checkSelector(`${path}.text.selector`, selector));
      }
      return issues;
    }
    default:
      return [issue(path, 'unknown-atom', `unknown condition atom: ${kind}`)];
  }
}

/** Shared atom-field checker: shape, unknown-field rejection, string caps. */
function atomFields(
  atom: unknown,
  allowed: string[],
  path: string,
): { issues: ValidationIssue[]; fields: Record<string, unknown> } {
  const issues: ValidationIssue[] = [];
  if (typeof atom !== 'object' || atom === null || Array.isArray(atom)) {
    return { issues: [issue(path, 'invalid-atom', 'atom must be an object')], fields: {} };
  }
  const fields = atom as Record<string, unknown>;
  for (const key of Object.keys(fields)) {
    if (!allowed.includes(key)) {
      issues.push(issue(`${path}.${key}`, 'unknown-field', `unknown field for ${path}`));
    }
  }
  return { issues, fields };
}
