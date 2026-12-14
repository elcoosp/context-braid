/**
 * The `adapter.json` v1 structural validator (`docs/milestones/M33.md` T3):
 * enforces the ten required top-level fields, the field whitelists (any
 * unknown field is an error — adapters are data, INV-11), id/URL/host syntax
 * and the expression-language caps. Semantic quality rules live in
 * `./lint`; this module decides whether the file *is* a v1 manifest at all.
 */
import {
  MAX_CONDITION_NODES,
  countConditionNodes,
  validateCondition,
} from './expression.ts';
import type { AdapterManifest, ValidationIssue } from './types.ts';

const ID_PATTERN = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const HOST_PATTERN = /^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/;
const TOP_LEVEL_FIELDS = [
  'format',
  'formatVersion',
  'id',
  'name',
  'urls',
  'capabilities',
  'signals',
  'conversation',
  'artifacts',
  'health',
  'turn',
  'task',
  'permissions',
  'hooks',
  'i18n',
  'composer',
  // M148 T1 (`docs/milestones/M148.md`): the last-response extraction
  // surface — data-only selectors for the assistant's final message.
  'lastResponse',
  // M205 T2 (`docs/milestones/M205.md`): recognition/ownership metadata
  // and the deprecation record — data about the adapter, not code.
  'ownership',
  'deprecated',
] as const;
const REQUIRED_FIELDS = [
  'format',
  'formatVersion',
  'id',
  'name',
  'urls',
  'capabilities',
  'signals',
  'artifacts',
  'health',
  'i18n',
] as const;
const CAPABILITIES = [
  'dom-state',
  'zip-download',
  'network-signals',
  'conversation-id',
  'streaming',
  'long-running-task',
  // M146 T1 (`docs/milestones/M146.md`): the composer-delivery surface.
  'composer',
  // M148 T1 (`docs/milestones/M148.md`): the last-response extraction
  // surface.
  'last_response',
] as const;
const STATUSES = ['idle', 'working', 'needs_attention', 'completed'] as const;
/** The M43 task lifecycle phases (`docs/milestones/M43.md` T1). */
const TASK_PHASES = ['queued', 'running', 'waiting_review', 'pr_opened', 'failed'] as const;

function issue(path: string, code: string, message: string): ValidationIssue {
  return { path, code, message };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function checkRegexAt(path: string, pattern: unknown): ValidationIssue[] {
  if (typeof pattern !== 'string') {
    return [issue(path, 'invalid-type', 'expected a string pattern')];
  }
  try {
    new RegExp(pattern);
  } catch {
    return [issue(path, 'invalid-regex', `not a valid regular expression: ${pattern}`)];
  }
  return [];
}

/** Validates a Chrome match pattern: https scheme, sane host, path present. */
function checkMatchPattern(path: string, match: unknown): ValidationIssue[] {
  if (typeof match !== 'string' || match.length === 0 || match.length > 200) {
    return [issue(path, 'match-pattern-invalid', 'match must be a 1..200 char string')];
  }
  const parsed = /^https:\/\/([^/]+)(\/.*)$/.exec(match);
  if (!parsed) {
    return [
      issue(
        path,
        'match-pattern-invalid',
        'match must be an https:// Chrome match pattern with a path',
      ),
    ];
  }
  const host = parsed[1] ?? '';
  const pathPart = parsed[2] ?? '';
  if (host.includes(':') || host.includes('/') || host.trim() !== host) {
    return [issue(path, 'match-pattern-invalid', `invalid host in match pattern: ${host}`)];
  }
  // Chrome allows `*` only as a whole leftmost host label: `*.z.ai`.
  if (host.includes('*') && !host.startsWith('*.')) {
    return [issue(path, 'match-pattern-invalid', `wildcard must be the leftmost label: ${host}`)];
  }
  if (!pathPart.startsWith('/')) {
    return [issue(path, 'match-pattern-invalid', 'match pattern path must start with /')];
  }
  return [];
}

/**
 * Validates `value` as an adapter.json v1 manifest. Returns every issue;
 * an empty array means the manifest is structurally valid v1.
 */
export function validateAdapter(value: unknown): ValidationIssue[] {
  const issues: ValidationIssue[] = [];
  if (!isRecord(value)) {
    return [issue('$', 'invalid-manifest', 'adapter manifest must be a JSON object')];
  }
  const manifest = value as Record<string, unknown>;

  for (const key of Object.keys(manifest)) {
    if (!(TOP_LEVEL_FIELDS as readonly string[]).includes(key)) {
      issues.push(issue(key, 'unknown-field', `unknown top-level field: ${key}`));
    }
  }
  for (const field of REQUIRED_FIELDS) {
    if (manifest[field] === undefined) {
      issues.push(issue(field, `missing-${field}`, `missing required field: ${field}`));
    }
  }

  if (manifest['format'] !== 'context-braid/adapter') {
    issues.push(issue('format', 'invalid-format', "format must be 'context-braid/adapter'"));
  }
  if (manifest['formatVersion'] !== 1) {
    issues.push(issue('formatVersion', 'invalid-format-version', 'formatVersion must be 1'));
  }

  const id = manifest['id'];
  if (id !== undefined && (typeof id !== 'string' || !ID_PATTERN.test(id) || id.length > 32)) {
    issues.push(issue('id', 'invalid-id', 'id must be kebab-case [a-z0-9-], at most 32 chars'));
  }

  const name = manifest['name'];
  if (name !== undefined && (typeof name !== 'string' || name.trim().length === 0 || name.length > 120)) {
    issues.push(issue('name', 'invalid-name', 'name must be a non-empty string of at most 120 chars'));
  }

  // urls[]
  const urls = manifest['urls'];
  if (urls !== undefined) {
    if (!Array.isArray(urls) || urls.length === 0 || urls.length > 16) {
      issues.push(issue('urls', 'empty-urls', 'urls must be a non-empty array of at most 16 rules'));
    } else {
      const seen = new Set<string>();
      for (const [index, rule] of urls.entries()) {
        const at = `urls[${index}]`;
        if (!isRecord(rule)) {
          issues.push(issue(at, 'invalid-type', 'url rule must be an object'));
          continue;
        }
        for (const key of Object.keys(rule)) {
          if (key !== 'match' && key !== 'pathRules') {
            issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in url rule'));
          }
        }
        issues.push(...checkMatchPattern(`${at}.match`, rule['match']));
        if (typeof rule['match'] === 'string') {
          seen.add(rule['match']);
        }
        const pathRules = rule['pathRules'];
        if (pathRules !== undefined) {
          if (!Array.isArray(pathRules)) {
            issues.push(issue(`${at}.pathRules`, 'invalid-type', 'pathRules must be an array'));
          } else {
            for (const [pIndex, pattern] of pathRules.entries()) {
              issues.push(...checkRegexAt(`${at}.pathRules[${pIndex}]`, pattern));
            }
          }
        }
      }
      if (seen.size !== urls.length) {
        issues.push(issue('urls', 'duplicate-match-pattern', 'urls contains duplicate match patterns'));
      }
    }
  }

  // capabilities
  const capabilities = manifest['capabilities'];
  if (capabilities !== undefined) {
    if (!Array.isArray(capabilities) || capabilities.length === 0) {
      issues.push(issue('capabilities', 'empty-capabilities', 'capabilities must be non-empty'));
    } else {
      for (const [index, capability] of capabilities.entries()) {
        if (!(CAPABILITIES as readonly string[]).includes(capability as string)) {
          issues.push(
            issue(
              `capabilities[${index}]`,
              'unknown-capability',
              `unknown capability: ${String(capability)}`,
            ),
          );
        }
      }
    }
  }

  // signals
  const signals = manifest['signals'];
  if (signals !== undefined) {
    if (!Array.isArray(signals) || signals.length === 0 || signals.length > 64) {
      issues.push(issue('signals', 'invalid-signals', 'signals must be a non-empty array of at most 64'));
    } else {
      for (const [index, signal] of signals.entries()) {
        const at = `signals[${index}]`;
        if (!isRecord(signal)) {
          issues.push(issue(at, 'invalid-type', 'signal must be an object'));
          continue;
        }
        for (const key of Object.keys(signal)) {
          if (key !== 'id' && key !== 'priority' && key !== 'status' && key !== 'when') {
            issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in signal'));
          }
        }
        const signalId = signal['id'];
        if (typeof signalId !== 'string' || !ID_PATTERN.test(signalId) || signalId.length > 64) {
          issues.push(issue(`${at}.id`, 'invalid-id', 'signal id must be kebab-case, at most 64 chars'));
        }
        const priority = signal['priority'];
        if (typeof priority !== 'number' || !Number.isInteger(priority)) {
          issues.push(issue(`${at}.priority`, 'invalid-priority', 'priority must be an integer'));
        }
        const status = signal['status'];
        if (status !== undefined && !(STATUSES as readonly string[]).includes(status as string)) {
          issues.push(issue(`${at}.status`, 'unknown-status', `unknown status: ${String(status)}`));
        }
        if (signal['when'] === undefined) {
          issues.push(issue(`${at}.when`, 'missing-when', 'signal requires a when condition'));
        } else {
          issues.push(...validateCondition(signal['when'], `${at}.when`));
          if (countConditionNodes(signal['when'] as never) > MAX_CONDITION_NODES) {
            issues.push(
              issue(
                `${at}.when`,
                'expression-too-large',
                `condition exceeds ${MAX_CONDITION_NODES} nodes`,
              ),
            );
          }
        }
      }
    }
  }

  // conversation
  const conversation = manifest['conversation'];
  if (conversation !== undefined) {
    if (!isRecord(conversation)) {
      issues.push(issue('conversation', 'invalid-type', 'conversation must be an object'));
    } else {
      for (const key of Object.keys(conversation)) {
        if (
          key !== 'id' &&
          key !== 'title' &&
          key !== 'promptSelectors' &&
          // M36 T1: generic-title sets and the inline-error root moved from
          // extractor literals into adapter data.
          key !== 'genericTitles' &&
          key !== 'genericTitlePrefixes' &&
          key !== 'inlineErrorRoot'
        ) {
          issues.push(
            issue(`conversation.${key}`, 'unknown-field', 'unknown field in conversation'),
          );
        }
      }
      const conversationId = conversation['id'];
      if (conversationId !== undefined) {
        issues.push(...validateConversationId('conversation.id', conversationId));
      }
      const title = conversation['title'];
      if (title !== undefined) {
        issues.push(...validateConversationTitle('conversation.title', title));
      }
      const promptSelectors = conversation['promptSelectors'];
      if (promptSelectors !== undefined) {
        if (!Array.isArray(promptSelectors)) {
          issues.push(
            issue('conversation.promptSelectors', 'invalid-type', 'promptSelectors must be an array'),
          );
        } else {
          for (const [index, selector] of promptSelectors.entries()) {
            if (typeof selector !== 'string' || selector.length === 0 || selector.length > 300) {
              issues.push(
                issue(
                  `conversation.promptSelectors[${index}]`,
                  'invalid-selector',
                  'selector must be a 1..300 char string',
                ),
              );
            }
          }
        }
      }
      // M36 T1: generic titles/prefixes are bounded marker strings.
      for (const listKey of ['genericTitles', 'genericTitlePrefixes'] as const) {
        const list = conversation[listKey];
        if (list === undefined) continue;
        const at = `conversation.${listKey}`;
        if (!Array.isArray(list) || list.length === 0 || list.length > 32) {
          issues.push(issue(at, 'invalid-type', `${listKey} must be a non-empty array of at most 32`));
          continue;
        }
        for (const [index, marker] of list.entries()) {
          if (typeof marker !== 'string' || marker.length === 0 || marker.length > 64) {
            issues.push(
              issue(`${at}[${index}]`, 'invalid-contains', 'title marker must be a 1..64 char string'),
            );
          }
        }
      }
      const inlineErrorRoot = conversation['inlineErrorRoot'];
      if (
        inlineErrorRoot !== undefined &&
        (typeof inlineErrorRoot !== 'string' ||
          inlineErrorRoot.length === 0 ||
          inlineErrorRoot.length > 300)
      ) {
        issues.push(
          issue('conversation.inlineErrorRoot', 'invalid-selector', 'selector must be a 1..300 char string'),
        );
      }
    }
  }

  // artifacts
  const artifacts = manifest['artifacts'];
  if (artifacts !== undefined) {
    if (!isRecord(artifacts)) {
      issues.push(issue('artifacts', 'invalid-type', 'artifacts must be an object'));
    } else {
      for (const key of Object.keys(artifacts)) {
        if (
          key !== 'downloadSelectors' &&
          key !== 'urlRules' &&
          key !== 'allowedDownloadHosts' &&
          key !== 'pathDenyPrefixes' &&
          // M132 T1: the declared artifact sources the capture pipeline
          // normalizes into jobs (links, buttons, API endpoints, code
          // blocks, generated-file lists).
          key !== 'sources' &&
          // M36 T1: the declared suppression condition for ZIP completion
          // detection (the audited google /search behavior).
          key !== 'zipDeniedWhen'
        ) {
          issues.push(issue(`artifacts.${key}`, 'unknown-field', 'unknown field in artifacts'));
        }
      }
      const hosts = artifacts['allowedDownloadHosts'];
      if (!Array.isArray(hosts) || hosts.length === 0 || hosts.length > 16) {
        issues.push(
          issue(
            'artifacts.allowedDownloadHosts',
            'invalid-hosts',
            'allowedDownloadHosts must be a non-empty array of at most 16 hostnames',
          ),
        );
      } else {
        for (const [index, host] of hosts.entries()) {
          if (typeof host !== 'string' || !HOST_PATTERN.test(host) || host.length > 255) {
            issues.push(
              issue(
                `artifacts.allowedDownloadHosts[${index}]`,
                'invalid-host',
                `not a hostname: ${String(host)}`,
              ),
            );
          }
        }
      }
      const downloadSelectors = artifacts['downloadSelectors'];
      if (downloadSelectors !== undefined) {
        if (!Array.isArray(downloadSelectors)) {
          issues.push(
            issue('artifacts.downloadSelectors', 'invalid-type', 'downloadSelectors must be an array'),
          );
        } else {
          for (const [index, selector] of downloadSelectors.entries()) {
            if (typeof selector !== 'string' || selector.length === 0 || selector.length > 300) {
              issues.push(
                issue(
                  `artifacts.downloadSelectors[${index}]`,
                  'invalid-selector',
                  'selector must be a 1..300 char string',
                ),
              );
            }
          }
        }
      }
      const urlRules = artifacts['urlRules'];
      if (urlRules !== undefined) {
        if (!Array.isArray(urlRules)) {
          issues.push(issue('artifacts.urlRules', 'invalid-type', 'urlRules must be an array'));
        } else {
          for (const [index, rule] of urlRules.entries()) {
            const at = `artifacts.urlRules[${index}]`;
            if (!isRecord(rule)) {
              issues.push(issue(at, 'invalid-type', 'url rule must be an object'));
              continue;
            }
            for (const key of Object.keys(rule)) {
              if (key !== 'hostSuffix' && key !== 'pathPattern') {
                issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in url rule'));
              }
            }
            const hostSuffix = rule['hostSuffix'];
            if (
              hostSuffix !== undefined &&
              (typeof hostSuffix !== 'string' || !HOST_PATTERN.test(hostSuffix))
            ) {
              issues.push(issue(`${at}.hostSuffix`, 'invalid-host', `not a hostname suffix: ${String(hostSuffix)}`));
            }
            if (rule['pathPattern'] !== undefined) {
              issues.push(...checkRegexAt(`${at}.pathPattern`, rule['pathPattern']));
            }
          }
        }
      }
      const denyPrefixes = artifacts['pathDenyPrefixes'];
      if (denyPrefixes !== undefined) {
        if (!Array.isArray(denyPrefixes)) {
          issues.push(
            issue('artifacts.pathDenyPrefixes', 'invalid-type', 'pathDenyPrefixes must be an array'),
          );
        } else {
          for (const [index, prefix] of denyPrefixes.entries()) {
            if (typeof prefix !== 'string' || !prefix.startsWith('/') || prefix.length > 200) {
              issues.push(
                issue(
                  `artifacts.pathDenyPrefixes[${index}]`,
                  'invalid-prefix',
                  'deny prefix must start with / and be at most 200 chars',
                ),
              );
            }
          }
        }
      }
      // M36 T1: zipDeniedWhen reuses the restricted condition language.
      const zipDeniedWhen = artifacts['zipDeniedWhen'];
      if (zipDeniedWhen !== undefined) {
        issues.push(...validateCondition(zipDeniedWhen, 'artifacts.zipDeniedWhen'));
        if (countConditionNodes(zipDeniedWhen as never) > MAX_CONDITION_NODES) {
          issues.push(
            issue(
              'artifacts.zipDeniedWhen',
              'expression-too-large',
              `condition exceeds ${MAX_CONDITION_NODES} nodes`,
            ),
          );
        }
      }
      // M132 T1: the declared artifact sources. All kinds are data (INV-11);
      // a selector is required wherever the source resolves inside the page
      // and a urlPattern wherever it resolves on the wire.
      const sources = artifacts['sources'];
      if (sources !== undefined) {
        if (!Array.isArray(sources)) {
          issues.push(issue('artifacts.sources', 'invalid-type', 'sources must be an array'));
        } else if (sources.length > 16) {
          issues.push(
            issue('artifacts.sources', 'invalid-sources', 'sources must hold at most 16 entries'),
          );
        } else {
          const SOURCE_KINDS = new Set(['link', 'button', 'api_endpoint', 'code_block', 'generated_files']);
          for (const [index, source] of sources.entries()) {
            const at = `artifacts.sources[${index}]`;
            if (!isRecord(source)) {
              issues.push(issue(at, 'invalid-type', 'artifact source must be an object'));
              continue;
            }
            for (const key of Object.keys(source)) {
              if (
                key !== 'kind' &&
                key !== 'selector' &&
                key !== 'containerSelector' &&
                key !== 'itemTextPattern' &&
                key !== 'urlPattern' &&
                key !== 'filenamePattern'
              ) {
                issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in artifact source'));
              }
            }
            const kind = source['kind'];
            if (typeof kind !== 'string' || !SOURCE_KINDS.has(kind)) {
              issues.push(
                issue(`${at}.kind`, 'invalid-kind', `kind must be one of ${[...SOURCE_KINDS].join(', ')}`),
              );
            }
            const selector = source['selector'];
            if (selector !== undefined && (typeof selector !== 'string' || selector.length === 0 || selector.length > 300)) {
              issues.push(issue(`${at}.selector`, 'invalid-selector', 'selector must be a 1..300 char string'));
            }
            if ((kind === 'button' || kind === 'code_block' || kind === 'generated_files') && typeof selector !== 'string') {
              issues.push(issue(`${at}.selector`, 'missing-selector', `${kind} sources must declare a selector`));
            }
            const containerSelector = source['containerSelector'];
            if (
              containerSelector !== undefined &&
              (typeof containerSelector !== 'string' || containerSelector.length === 0 || containerSelector.length > 300)
            ) {
              issues.push(
                issue(`${at}.containerSelector`, 'invalid-selector', 'containerSelector must be a 1..300 char string'),
              );
            }
            const itemTextPattern = source['itemTextPattern'];
            if (itemTextPattern !== undefined) {
              issues.push(...checkRegexAt(`${at}.itemTextPattern`, itemTextPattern));
            }
            const urlPattern = source['urlPattern'];
            if (urlPattern !== undefined) {
              issues.push(...checkRegexAt(`${at}.urlPattern`, urlPattern));
            } else if (kind === 'api_endpoint') {
              issues.push(issue(`${at}.urlPattern`, 'missing-url-pattern', 'api_endpoint sources must declare a urlPattern'));
            }
            const filenamePattern = source['filenamePattern'];
            if (filenamePattern !== undefined && (typeof filenamePattern !== 'string' || filenamePattern.length > 200)) {
              issues.push(issue(`${at}.filenamePattern`, 'invalid-filename-pattern', 'filenamePattern must be a at most 200 char string'));
            }
          }
        }
      }
    }
  }

  // health
  const health = manifest['health'];
  if (health !== undefined) {
    if (!isRecord(health)) {
      issues.push(issue('health', 'invalid-type', 'health must be an object'));
    } else {
      for (const key of Object.keys(health)) {
        if (key !== 'checks') {
          issues.push(issue(`health.${key}`, 'unknown-field', 'unknown field in health'));
        }
      }
      const checks = health['checks'];
      if (!Array.isArray(checks) || checks.length > 32) {
        issues.push(issue('health.checks', 'invalid-checks', 'health.checks must be an array of at most 32'));
      } else {
        for (const [index, check] of checks.entries()) {
          const at = `health.checks[${index}]`;
          if (!isRecord(check)) {
            issues.push(issue(at, 'invalid-type', 'health check must be an object'));
            continue;
          }
          for (const key of Object.keys(check)) {
            if (key !== 'id' && key !== 'selector' && key !== 'expect' && key !== 'description') {
              issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in health check'));
            }
          }
          if (typeof check['id'] !== 'string' || !ID_PATTERN.test(check['id'] as string)) {
            issues.push(issue(`${at}.id`, 'invalid-id', 'check id must be kebab-case'));
          }
          if (typeof check['selector'] !== 'string' || (check['selector'] as string).length === 0) {
            issues.push(issue(`${at}.selector`, 'invalid-selector', 'selector must be a non-empty string'));
          }
          const expect = check['expect'];
          if (expect !== undefined && expect !== 'present' && expect !== 'missing') {
            issues.push(issue(`${at}.expect`, 'invalid-expect', `unknown expect: ${String(expect)}`));
          }
        }
      }
    }
  }

  // turn anchors (M40 T1): optional selector arrays, shape-checked like the
  // health canaries; the arrays cap at 8 selectors each.
  const turn = manifest['turn'];
  if (turn !== undefined) {
    if (!isRecord(turn)) {
      issues.push(issue('turn', 'invalid-type', 'turn must be an object'));
    } else {
      for (const key of Object.keys(turn)) {
        if (
          key !== 'streaming' &&
          key !== 'composerLocked' &&
          key !== 'assistantMessage' &&
          // M36 T1: the live working-step label selector.
          key !== 'stepLabel'
        ) {
          issues.push(issue(`turn.${key}`, 'unknown-field', 'unknown field in turn anchors'));
        }
      }
      const stepLabel = turn['stepLabel'];
      if (
        stepLabel !== undefined &&
        (typeof stepLabel !== 'string' || stepLabel.length === 0 || stepLabel.length > 256)
      ) {
        issues.push(
          issue('turn.stepLabel', 'invalid-selector', 'selector must be a non-empty string of at most 256 chars'),
        );
      }
      const anchorGroups: Array<[string, unknown]> = [
        ['streaming', turn['streaming']],
        ['composerLocked', turn['composerLocked']],
        ['assistantMessage', turn['assistantMessage']],
      ];
      for (const [group, selectors] of anchorGroups) {
        if (selectors === undefined) continue;
        const at = `turn.${group}`;
        if (!Array.isArray(selectors) || selectors.length === 0 || selectors.length > 8) {
          issues.push(
            issue(at, 'invalid-turn-anchors', `${group} must be a non-empty array of at most 8 selectors`),
          );
          continue;
        }
        for (const [index, selector] of selectors.entries()) {
          if (typeof selector !== 'string' || selector.length === 0 || selector.length > 256) {
            issues.push(
              issue(`${at}[${index}]`, 'invalid-selector', 'selector must be a non-empty string of at most 256 chars'),
            );
          }
        }
      }
    }
  }

  // composer-delivery surface (M146 T1): data-only selectors the
  // delivery engine interprets structurally (no code, no eval). The
  // section is optional; a declared section must carry the `composer`
  // capability so the runtime surface and the data stay in sync.
  const composer = manifest['composer'];
  if (composer !== undefined) {
    if (!isRecord(composer)) {
      issues.push(issue('composer', 'invalid-type', 'composer must be an object'));
    } else {
      for (const key of Object.keys(composer)) {
        if (key !== 'input' && key !== 'fileInput') {
          issues.push(issue(`composer.${key}`, 'unknown-field', 'unknown field in composer'));
        }
      }
      const selectorGroups: Array<[string, unknown, boolean]> = [
        ['input', composer['input'], true],
        ['fileInput', composer['fileInput'], false],
      ];
      for (const [group, selectors, required] of selectorGroups) {
        if (selectors === undefined) {
          if (required) {
            issues.push(
              issue(
                `composer.${group}`,
                'missing-field',
                `composer.${group} must be a non-empty array of at most 8 selectors`,
              ),
            );
          }
          continue;
        }
        const at = `composer.${group}`;
        if (!Array.isArray(selectors) || selectors.length === 0 || selectors.length > 8) {
          issues.push(
            issue(at, 'invalid-selectors', `${group} must be a non-empty array of at most 8 selectors`),
          );
          continue;
        }
        for (const [index, selector] of selectors.entries()) {
          if (typeof selector !== 'string' || selector.length === 0 || selector.length > 256) {
            issues.push(
              issue(`${at}[${index}]`, 'invalid-selector', 'selector must be a non-empty string of at most 256 chars'),
            );
          }
        }
      }
      const capabilities = manifest['capabilities'];
      if (Array.isArray(capabilities) && !capabilities.includes('composer')) {
        issues.push(
          issue('composer', 'missing-capability', 'a composer section requires the "composer" capability'),
        );
      }
    }
  }

  // last-response extraction surface (M148 T1): data-only selectors and
  // language tokens the extraction engine interprets structurally (no
  // code, no eval). The section is optional; a declared section must
  // carry the `last_response` capability so the runtime surface and the
  // data stay in sync (the composer cross-check's mirror).
  const lastResponse = manifest['lastResponse'];
  if (lastResponse !== undefined) {
    if (!isRecord(lastResponse)) {
      issues.push(issue('lastResponse', 'invalid-type', 'lastResponse must be an object'));
    } else {
      for (const key of Object.keys(lastResponse)) {
        if (key !== 'messages' && key !== 'codeBlocks' && key !== 'commandLanguages') {
          issues.push(issue(`lastResponse.${key}`, 'unknown-field', 'unknown field in lastResponse'));
        }
      }
      const selectorGroups: Array<[string, unknown]> = [
        ['messages', lastResponse['messages']],
        ['codeBlocks', lastResponse['codeBlocks']],
      ];
      for (const [group, selectors] of selectorGroups) {
        const at = `lastResponse.${group}`;
        if (!Array.isArray(selectors) || selectors.length === 0 || selectors.length > 8) {
          issues.push(
            issue(at, 'invalid-selectors', `${group} must be a non-empty array of at most 8 selectors`),
          );
          continue;
        }
        for (const [index, selector] of selectors.entries()) {
          if (typeof selector !== 'string' || selector.length === 0 || selector.length > 256) {
            issues.push(
              issue(`${at}[${index}]`, 'invalid-selector', 'selector must be a non-empty string of at most 256 chars'),
            );
          }
        }
      }
      const commandLanguages = lastResponse['commandLanguages'];
      if (commandLanguages !== undefined) {
        const at = 'lastResponse.commandLanguages';
        if (!Array.isArray(commandLanguages) || commandLanguages.length > 16) {
          issues.push(
            issue(at, 'invalid-languages', 'commandLanguages must be an array of at most 16 tokens'),
          );
        } else {
          for (const [index, token] of commandLanguages.entries()) {
            if (
              typeof token !== 'string' ||
              token.length === 0 ||
              token.length > 32 ||
              token !== token.toLowerCase()
            ) {
              issues.push(
                issue(
                  `${at}[${index}]`,
                  'invalid-language',
                  'language token must be a non-empty lower-case string of at most 32 chars',
                ),
              );
            }
          }
        }
      }
      const capabilities = manifest['capabilities'];
      if (Array.isArray(capabilities) && !capabilities.includes('last_response')) {
        issues.push(
          issue('lastResponse', 'missing-capability', 'a lastResponse section requires the "last_response" capability'),
        );
      }
    }
  }

  // task surface (M43 T1): phase signals reuse the restricted condition
  // language; extraction rules mirror the conversation shapes.
  const task = manifest['task'];
  if (task !== undefined) {
    if (!isRecord(task)) {
      issues.push(issue('task', 'invalid-type', 'task must be an object'));
    } else {
      for (const key of Object.keys(task)) {
        if (key !== 'phases' && key !== 'taskId' && key !== 'repo' && key !== 'branch' && key !== 'prLink' && key !== 'progress' && key !== 'poll') {
          issues.push(issue(`task.${key}`, 'unknown-field', 'unknown field in task'));
        }
      }
      const phases = task['phases'];
      if (!Array.isArray(phases) || phases.length === 0 || phases.length > 16) {
        issues.push(issue('task.phases', 'invalid-phases', 'task.phases must be a non-empty array of at most 16'));
      } else {
        for (const [index, phase] of phases.entries()) {
          const at = `task.phases[${index}]`;
          if (!isRecord(phase)) {
            issues.push(issue(at, 'invalid-type', 'task phase must be an object'));
            continue;
          }
          for (const key of Object.keys(phase)) {
            if (key !== 'id' && key !== 'phase' && key !== 'priority' && key !== 'when') {
              issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in task phase'));
            }
          }
          const phaseId = phase['id'];
          if (typeof phaseId !== 'string' || !ID_PATTERN.test(phaseId) || phaseId.length > 64) {
            issues.push(issue(`${at}.id`, 'invalid-id', 'task phase id must be kebab-case, at most 64 chars'));
          }
          const phaseName = phase['phase'];
          if (!(TASK_PHASES as readonly string[]).includes(phaseName as string)) {
            issues.push(issue(`${at}.phase`, 'unknown-phase', `unknown task phase: ${String(phaseName)}`));
          }
          const priority = phase['priority'];
          if (typeof priority !== 'number' || !Number.isInteger(priority) || priority < 0 || priority > 1000) {
            issues.push(issue(`${at}.priority`, 'invalid-priority', 'priority must be an integer in 0..1000'));
          }
          if (phase['when'] === undefined) {
            issues.push(issue(`${at}.when`, 'missing-when', 'task phase requires a when condition'));
          } else {
            issues.push(...validateCondition(phase['when'], `${at}.when`));
            if (countConditionNodes(phase['when'] as never) > MAX_CONDITION_NODES) {
              issues.push(
                issue(`${at}.when`, 'expression-too-large', `condition exceeds ${MAX_CONDITION_NODES} nodes`),
              );
            }
          }
        }
      }
      const taskId = task['taskId'];
      if (taskId !== undefined) {
        if (!isRecord(taskId) || taskId['from'] !== 'url-path') {
          issues.push(issue('task.taskId', 'invalid-from', 'task.taskId must be a url-path extraction'));
        } else {
          for (const key of Object.keys(taskId)) {
            if (key !== 'from' && key !== 'pattern' && key !== 'group') {
              issues.push(issue(`task.taskId.${key}`, 'unknown-field', 'unknown field in taskId extraction'));
            }
          }
          issues.push(...checkRegexAt('task.taskId.pattern', taskId['pattern']));
        }
      }
      for (const extractionKey of ['repo', 'branch'] as const) {
        const extraction = task[extractionKey];
        if (extraction === undefined) continue;
        issues.push(...validateTaskExtraction(`task.${extractionKey}`, extraction));
      }
      const prLink = task['prLink'];
      if (prLink !== undefined) {
        if (!isRecord(prLink)) {
          issues.push(issue('task.prLink', 'invalid-type', 'task.prLink must be an object'));
        } else {
          for (const key of Object.keys(prLink)) {
            if (key !== 'selector' && key !== 'attribute') {
              issues.push(issue(`task.prLink.${key}`, 'unknown-field', 'unknown field in prLink'));
            }
          }
          if (typeof prLink['selector'] !== 'string' || (prLink['selector'] as string).length === 0 || (prLink['selector'] as string).length > 300) {
            issues.push(issue('task.prLink.selector', 'invalid-selector', 'selector must be a 1..300 char string'));
          }
        }
      }
      const progress = task['progress'];
      if (progress !== undefined) {
        if (!isRecord(progress) || typeof progress['selector'] !== 'string' || (progress['selector'] as string).length === 0 || (progress['selector'] as string).length > 300) {
          issues.push(issue('task.progress', 'invalid-selector', 'task.progress must be { selector: 1..300 char string }'));
        }
      }
      const poll = task['poll'];
      if (poll !== undefined) {
        if (!isRecord(poll)) {
          issues.push(issue('task.poll', 'invalid-type', 'task.poll must be an object'));
        } else {
          for (const key of Object.keys(poll)) {
            if (key !== 'titleMarkers') {
              issues.push(issue(`task.poll.${key}`, 'unknown-field', 'unknown field in task.poll'));
            }
          }
          const markers = poll['titleMarkers'];
          if (!Array.isArray(markers) || markers.length === 0 || markers.length > 32) {
            issues.push(issue('task.poll.titleMarkers', 'invalid-markers', 'titleMarkers must be a non-empty array of at most 32'));
          } else {
            for (const [index, marker] of markers.entries()) {
              const at = `task.poll.titleMarkers[${index}]`;
              if (!isRecord(marker)) {
                issues.push(issue(at, 'invalid-type', 'title marker must be an object'));
                continue;
              }
              for (const key of Object.keys(marker)) {
                if (key !== 'contains' && key !== 'phase') {
                  issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in title marker'));
                }
              }
              const contains = marker['contains'];
              if (typeof contains !== 'string' || contains.length === 0 || contains.length > 120) {
                issues.push(issue(`${at}.contains`, 'invalid-contains', 'contains must be a 1..120 char string'));
              }
              if (!(TASK_PHASES as readonly string[]).includes(marker['phase'] as string)) {
                issues.push(issue(`${at}.phase`, 'unknown-phase', `unknown task phase: ${String(marker['phase'])}`));
              }
            }
          }
        }
      }
    }
  }

  // permissions
  const permissions = manifest['permissions'];
  if (permissions !== undefined) {
    if (!isRecord(permissions)) {
      issues.push(issue('permissions', 'invalid-type', 'permissions must be an object'));
    } else {
      for (const key of Object.keys(permissions)) {
        if (key !== 'hostPermissions' && key !== 'privateApi') {
          issues.push(issue(`permissions.${key}`, 'unknown-field', 'unknown field in permissions'));
        }
      }
      const hostPermissions = permissions['hostPermissions'];
      if (hostPermissions !== undefined) {
        if (!Array.isArray(hostPermissions)) {
          issues.push(
            issue('permissions.hostPermissions', 'invalid-type', 'hostPermissions must be an array'),
          );
        } else {
          for (const [index, pattern] of hostPermissions.entries()) {
            issues.push(...checkMatchPattern(`permissions.hostPermissions[${index}]`, pattern));
          }
        }
      }
      const privateApi = permissions['privateApi'];
      if (privateApi !== undefined) {
        if (!isRecord(privateApi)) {
          issues.push(issue('permissions.privateApi', 'invalid-type', 'privateApi must be an object'));
        } else {
          for (const key of Object.keys(privateApi)) {
            if (key !== 'used' && key !== 'justification' && key !== 'endpoints') {
              issues.push(
                issue(`permissions.privateApi.${key}`, 'unknown-field', 'unknown field in privateApi'),
              );
            }
          }
          if (typeof privateApi['used'] !== 'boolean') {
            issues.push(issue('permissions.privateApi.used', 'invalid-type', 'used must be a boolean'));
          }
          // M36 T3: the endpoint markers are bounded urlContains strings.
          const endpoints = privateApi['endpoints'];
          if (endpoints !== undefined) {
            if (!Array.isArray(endpoints) || endpoints.length === 0 || endpoints.length > 16) {
              issues.push(
                issue(
                  'permissions.privateApi.endpoints',
                  'invalid-endpoints',
                  'endpoints must be a non-empty array of at most 16 markers',
                ),
              );
            } else {
              for (const [index, endpoint] of endpoints.entries()) {
                const at = `permissions.privateApi.endpoints[${index}]`;
                if (!isRecord(endpoint)) {
                  issues.push(issue(at, 'invalid-type', 'endpoint marker must be an object'));
                  continue;
                }
                for (const key of Object.keys(endpoint)) {
                  if (key !== 'urlContains' && key !== 'method' && key !== 'template' && key !== 'role') {
                    issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in endpoint marker'));
                  }
                }
                const urlContains = endpoint['urlContains'];
                if (typeof urlContains !== 'string' || urlContains.length === 0 || urlContains.length > 128) {
                  issues.push(
                    issue(`${at}.urlContains`, 'invalid-contains', 'urlContains must be a 1..128 char string'),
                  );
                }
                const method = endpoint['method'];
                if (method !== undefined && method !== 'GET' && method !== 'POST') {
                  issues.push(issue(`${at}.method`, 'invalid-method', 'method must be GET or POST'));
                }
                const template = endpoint['template'];
                if (
                  template !== undefined &&
                  (typeof template !== 'string' ||
                    !template.startsWith('/') ||
                    template.length > 200)
                ) {
                  issues.push(
                    issue(`${at}.template`, 'invalid-template', 'template must be a path starting with / of at most 200 chars'),
                  );
                } else if (typeof template === 'string') {
                  // M36 T3: only `{lower_case_ident}` placeholders may embed
                  // braces; the rest must be a plain URL path.
                  const withoutPlaceholders = template.replace(/\{[a-z_]+\}/g, '');
                  if (/[{}]/.test(withoutPlaceholders)) {
                    issues.push(
                      issue(`${at}.template`, 'invalid-template', 'template placeholders must be lower-case identifiers in braces'),
                    );
                  }
                }
                const role = endpoint['role'];
                if (
                  role !== undefined &&
                  (typeof role !== 'string' || !/^[a-z][a-z0-9-]{0,31}$/.test(role))
                ) {
                  issues.push(
                    issue(`${at}.role`, 'invalid-role', 'role must be kebab-case of at most 32 chars'),
                  );
                }
              }
            }
          }
        }
      }
    }
  }

  // hooks
  const hooks = manifest['hooks'];
  if (hooks !== undefined) {
    if (!Array.isArray(hooks)) {
      issues.push(issue('hooks', 'invalid-type', 'hooks must be an array'));
    } else {
      for (const [index, hook] of hooks.entries()) {
        const at = `hooks[${index}]`;
        if (!isRecord(hook)) {
          issues.push(issue(at, 'invalid-type', 'hook must be an object'));
          continue;
        }
        for (const key of Object.keys(hook)) {
          if (key !== 'module' && key !== 'sha256' && key !== 'reason') {
            issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in hook'));
          }
        }
        const moduleName = hook['module'];
        if (typeof moduleName !== 'string' || !/^[a-z0-9][a-z0-9._-]{0,63}$/.test(moduleName)) {
          issues.push(issue(`${at}.module`, 'invalid-hook-module', 'module must be a short package-like name'));
        }
        const sha256 = hook['sha256'];
        if (typeof sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(sha256)) {
          issues.push(issue(`${at}.sha256`, 'invalid-hook-sha256', 'sha256 must be 64 lowercase hex chars'));
        }
        const reason = hook['reason'];
        if (typeof reason !== 'string' || reason.trim().length === 0 || reason.length > 500) {
          issues.push(issue(`${at}.reason`, 'empty-hook-reason', 'hook requires a non-empty reason (M33 T2)'));
        }
      }
    }
  }

  // i18n
  const i18n = manifest['i18n'];
  if (i18n !== undefined) {
    if (!isRecord(i18n)) {
      issues.push(issue('i18n', 'invalid-type', 'i18n must be an object'));
    } else {
      for (const key of Object.keys(i18n)) {
        if (key !== 'displayName' && key !== 'displayNameNote') {
          issues.push(issue(`i18n.${key}`, 'unknown-field', 'unknown field in i18n'));
        }
      }
      const displayName = i18n['displayName'];
      if (
        displayName !== undefined &&
        (typeof displayName !== 'string' || displayName.trim().length === 0 || displayName.length > 80)
      ) {
        issues.push(issue('i18n.displayName', 'invalid-name', 'displayName must be a 1..80 char string'));
      }
    }
  }

  // ownership (M205 T2): recognition and ownership metadata. The shape
  // is checked here; the M205 contribution gate requires its presence.
  const ownership = manifest['ownership'];
  if (ownership !== undefined) {
    if (!isRecord(ownership)) {
      issues.push(issue('ownership', 'invalid-type', 'ownership must be an object'));
    } else {
      for (const key of Object.keys(ownership)) {
        if (key !== 'maintainer' && key !== 'since') {
          issues.push(issue(`ownership.${key}`, 'unknown-field', 'unknown field in ownership'));
        }
      }
      const maintainer = ownership['maintainer'];
      if (typeof maintainer !== 'string' || maintainer.length === 0 || maintainer.length > 64) {
        issues.push(
          issue('ownership.maintainer', 'invalid-maintainer', 'maintainer must be a 1..64 char handle'),
        );
      }
      const since = ownership['since'];
      if (typeof since !== 'string' || since.length === 0 || since.length > 32) {
        issues.push(
          issue('ownership.since', 'invalid-since', 'since must be a 1..32 char version'),
        );
      }
    }
  }

  // deprecated (M205 T2): the deprecation policy for abandoned adapters.
  const deprecated = manifest['deprecated'];
  if (deprecated !== undefined) {
    if (!isRecord(deprecated)) {
      issues.push(issue('deprecated', 'invalid-type', 'deprecated must be an object'));
    } else {
      for (const key of Object.keys(deprecated)) {
        if (key !== 'since' && key !== 'reason' && key !== 'successor') {
          issues.push(issue(`deprecated.${key}`, 'unknown-field', 'unknown field in deprecated'));
        }
      }
      const since = deprecated['since'];
      if (typeof since !== 'string' || since.length === 0 || since.length > 32) {
        issues.push(
          issue('deprecated.since', 'invalid-since', 'since must be a 1..32 char version'),
        );
      }
      const reason = deprecated['reason'];
      if (typeof reason !== 'string' || reason.trim().length === 0 || reason.length > 500) {
        issues.push(
          issue('deprecated.reason', 'invalid-reason', 'reason must be a 1..500 char string'),
        );
      }
      const successor = deprecated['successor'];
      if (
        successor !== undefined &&
        (typeof successor !== 'string' || !ID_PATTERN.test(successor) || successor.length > 32)
      ) {
        issues.push(
          issue('deprecated.successor', 'invalid-successor', 'successor must be a kebab-case adapter id'),
        );
      }
    }
  }

  return issues;
}

function validateConversationId(at: string, value: unknown): ValidationIssue[] {  if (!isRecord(value)) {
    return [issue(at, 'invalid-type', 'conversation.id must be an object')];
  }
  const from = value['from'];
  if (from === 'url-path') {
    const issues: ValidationIssue[] = [];
    for (const key of Object.keys(value)) {
      if (key !== 'from' && key !== 'pattern' && key !== 'group') {
        issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in url-path id'));
      }
    }
    issues.push(...checkRegexAt(`${at}.pattern`, value['pattern']));
    const group = value['group'];
    if (
      group !== undefined &&
      (typeof group !== 'number' || !Number.isInteger(group) || group < 1)
    ) {
      issues.push(issue(`${at}.group`, 'invalid-group', 'group must be a positive integer'));
    }
    return issues;
  }
  if (from === 'dom') {
    const issues: ValidationIssue[] = [];
    for (const key of Object.keys(value)) {
      if (key !== 'from' && key !== 'selector' && key !== 'attribute') {
        issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in dom id'));
      }
    }
    if (typeof value['selector'] !== 'string' || (value['selector'] as string).length === 0) {
      issues.push(issue(`${at}.selector`, 'invalid-selector', 'selector must be a non-empty string'));
    }
    return issues;
  }
  return [issue(`${at}.from`, 'invalid-from', `unknown conversation id source: ${String(from)}`)];
}

function validateConversationTitle(at: string, value: unknown): ValidationIssue[] {
  if (!isRecord(value)) {
    return [issue(at, 'invalid-type', 'conversation.title must be an object')];
  }
  const from = value['from'];
  if (from === 'title') {
    for (const key of Object.keys(value)) {
      if (key !== 'from') {
        return [issue(`${at}.${key}`, 'unknown-field', 'unknown field in title extraction')];
      }
    }
    return [];
  }
  if (from === 'dom') {
    const issues: ValidationIssue[] = [];
    for (const key of Object.keys(value)) {
      if (key !== 'from' && key !== 'selector' && key !== 'attribute') {
        issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in dom title'));
      }
    }
    if (typeof value['selector'] !== 'string' || (value['selector'] as string).length === 0) {
      issues.push(issue(`${at}.selector`, 'invalid-selector', 'selector must be a non-empty string'));
    }
    return issues;
  }
  return [issue(`${at}.from`, 'invalid-from', `unknown title source: ${String(from)}`)];
}

/** M43 T2: one task string extraction (repo/branch) — url-path/title regex
 * or DOM attribute, shape-checked like the conversation counterparts. */
function validateTaskExtraction(at: string, value: unknown): ValidationIssue[] {
  if (!isRecord(value)) {
    return [issue(at, 'invalid-type', 'task extraction must be an object')];
  }
  const from = value['from'];
  if (from === 'url-path' || from === 'title') {
    const issues: ValidationIssue[] = [];
    for (const key of Object.keys(value)) {
      if (key !== 'from' && key !== 'pattern' && key !== 'group') {
        issues.push(issue(`${at}.${key}`, 'unknown-field', `unknown field in ${String(from)} extraction`));
      }
    }
    issues.push(...checkRegexAt(`${at}.pattern`, value['pattern']));
    const group = value['group'];
    if (group !== undefined && (typeof group !== 'number' || !Number.isInteger(group) || group < 1)) {
      issues.push(issue(`${at}.group`, 'invalid-group', 'group must be a positive integer'));
    }
    return issues;
  }
  if (from === 'dom') {
    const issues: ValidationIssue[] = [];
    for (const key of Object.keys(value)) {
      if (key !== 'from' && key !== 'selector' && key !== 'attribute') {
        issues.push(issue(`${at}.${key}`, 'unknown-field', 'unknown field in dom extraction'));
      }
    }
    if (typeof value['selector'] !== 'string' || (value['selector'] as string).length === 0 || (value['selector'] as string).length > 300) {
      issues.push(issue(`${at}.selector`, 'invalid-selector', 'selector must be a 1..300 char string'));
    }
    return issues;
  }
  return [issue(`${at}.from`, 'invalid-from', `unknown task extraction source: ${String(from)}`)];
}
