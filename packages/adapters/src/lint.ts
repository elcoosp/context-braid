/**
 * The adapter linter (`docs/milestones/M33.md` T3, invoked via
 * `pnpm adapter:lint`): semantic quality and safety rules over an already
 * structurally-valid v1 manifest.
 *
 * Milestone acceptance criterion pinned here (quote for plan-fidelity):
 * - **M33 A2** — "Linter rejects selectors that are too broad (`*`, `div`)
 *   and adapters lacking health checks."
 */
import { tooBroadSelectors } from './expression.ts';
import type { AdapterManifest, Condition, LintFinding } from './types.ts';

function finding(
  rule: string,
  severity: 'error' | 'warning',
  path: string,
  message: string,
  selector?: string,
): LintFinding {
  return selector === undefined ? { rule, severity, path, message } : { rule, severity, path, message, selector };
}

/** Collects every selector string a manifest carries, with its location. */
function collectSelectors(manifest: AdapterManifest): Array<{ path: string; selector: string }> {
  const found: Array<{ path: string; selector: string }> = [];
  const walk = (node: Condition, path: string): void => {
    if ('all' in node) {
      node.all.forEach((child, index) => walk(child, `${path}.all[${index}]`));
    } else if ('any' in node) {
      node.any.forEach((child, index) => walk(child, `${path}.any[${index}]`));
    } else if ('not' in node) {
      walk(node.not, `${path}.not`);
    } else if ('dom' in node) {
      found.push({ path: `${path}.dom.selector`, selector: node.dom.selector });
    } else if ('text' in node) {
      found.push({ path: `${path}.text.selector`, selector: node.text.selector });
    }
  };
  manifest.signals.forEach((signal, index) => walk(signal.when, `signals[${index}].when`));
  manifest.artifacts.downloadSelectors?.forEach((selector, index) =>
    found.push({ path: `artifacts.downloadSelectors[${index}]`, selector }),
  );
  manifest.health.checks.forEach((check, index) =>
    found.push({ path: `health.checks[${index}].selector`, selector: check.selector }),
  );
  const conversation = manifest.conversation;
  if (conversation) {
    if (conversation.id?.from === 'dom') {
      found.push({ path: 'conversation.id.selector', selector: conversation.id.selector });
    }
    if (conversation.title?.from === 'dom') {
      found.push({ path: 'conversation.title.selector', selector: conversation.title.selector });
    }
    conversation.promptSelectors?.forEach((selector, index) =>
      found.push({ path: `conversation.promptSelectors[${index}]`, selector }),
    );
  }
  // M43 T2: the task surface carries selectors too — phase conditions ride
  // the condition walker above, the extraction/deep-link selectors here.
  const task = manifest.task;
  if (task) {
    for (const phase of task.phases) walk(phase.when, `task.phases.${phase.id}.when`);
    if (task.repo?.from === 'dom' && task.repo.selector) {
      found.push({ path: 'task.repo.selector', selector: task.repo.selector });
    }
    if (task.branch?.from === 'dom' && task.branch.selector) {
      found.push({ path: 'task.branch.selector', selector: task.branch.selector });
    }
    if (task.prLink) {
      found.push({ path: 'task.prLink.selector', selector: task.prLink.selector });
    }
    if (task.progress) {
      found.push({ path: 'task.progress.selector', selector: task.progress.selector });
    }
  }
  return found;
}

/** Host base a match pattern covers (`https://*.z.ai/*` → `z.ai`). */
function matchPatternHost(match: string): string | null {
  const parsed = /^https:\/\/([^/]+)(\/.*)$/.exec(match);
  if (!parsed) {
    return null;
  }
  return parsed[1] === undefined ? null : parsed[1].replace(/^\*\./, '').toLowerCase();
}

/**
 * Runs every lint rule over a manifest. Errors must be fixed before an
 * adapter ships; warnings are reported by `pnpm adapter:lint` but allowed.
 */
export function lintAdapter(manifest: AdapterManifest): LintFinding[] {
  const findings: LintFinding[] = [];

  // A2: selectors that are too broad are rejected, wherever they appear.
  for (const { path, selector } of collectSelectors(manifest)) {
    for (const broad of tooBroadSelectors(selector)) {
      findings.push(
        finding(
          'selector-too-broad',
          'error',
          path,
          `selector "${broad}" is too broad: it can match vendor-agnostic DOM and rots silently (M33 A2)`,
          broad,
        ),
      );
    }
  }

  // A2: adapters must carry health checks.
  if (manifest.health.checks.length === 0) {
    findings.push(
      finding(
        'health-check-missing',
        'error',
        'health.checks',
        'adapter lacks health self-checks; selector rot would go unnoticed (M33 A2)',
      ),
    );
  }

  // Signal priorities stay inside the documented 0..1000 band.
  manifest.signals.forEach((signal, index) => {
    if (signal.priority < 0 || signal.priority > 1000) {
      findings.push(
        finding(
          'priority-out-of-range',
          'error',
          `signals[${index}].priority`,
          `priority ${signal.priority} outside 0..1000`,
        ),
      );
    }
  });

  // Duplicate match patterns make host routing ambiguous.
  const seenPatterns = new Set<string>();
  for (const [index, rule] of manifest.urls.entries()) {
    if (seenPatterns.has(rule.match)) {
      findings.push(
        finding(
          'duplicate-match-pattern',
          'error',
          `urls[${index}].match`,
          `duplicate match pattern: ${rule.match}`,
        ),
      );
    }
    seenPatterns.add(rule.match);
  }

  // Private-API use must carry a written justification (M0 H-012, INV-09).
  const privateApi = manifest.permissions?.privateApi;
  if (privateApi?.used && !privateApi.justification?.trim()) {
    findings.push(
      finding(
        'private-api-unjustified',
        'error',
        'permissions.privateApi',
        'private-API use must document why it is needed and how untrusted responses stay data (M0 H-012)',
      ),
    );
  }

  // Download hosts should live inside the URLs the adapter covers.
  const coveredHosts = manifest.urls
    .map((rule) => matchPatternHost(rule.match))
    .filter((host): host is string => host !== null);
  manifest.artifacts.allowedDownloadHosts.forEach((host, index) => {
    const related = coveredHosts.some(
      (covered) => host === covered || host.endsWith(`.${covered}`) || covered.endsWith(`.${host}`),
    );
    if (!related) {
      findings.push(
        finding(
          'download-host-unrelated',
          'warning',
          `artifacts.allowedDownloadHosts[${index}]`,
          `host ${host} is not covered by any declared url rule`,
        ),
      );
    }
  });

  // conversation-id capability without an extraction rule is a dead claim.
  if (manifest.capabilities.includes('conversation-id') && !manifest.conversation?.id) {
    findings.push(
      finding(
        'conversation-id-missing',
        'warning',
        'conversation.id',
        'capability conversation-id declared but conversation.id extraction is missing',
      ),
    );
  }

  // Every interactive adapter should distinguish working from attention.
  const mapped = new Set(manifest.signals.flatMap((s) => (s.status ? [s.status] : [])));
  for (const status of ['working', 'needs_attention'] as const) {
    if (!mapped.has(status) && mapped.size > 0) {
      findings.push(
        finding(
          'status-partially-mapped',
          'warning',
          'signals',
          `no signal maps the ${status} status`,
        ),
      );
    }
  }

  // M43: the long-running-task capability and the task surface co-declare.
  if (manifest.capabilities.includes('long-running-task') && !manifest.task) {
    findings.push(
      finding(
        'task-capability-without-task',
        'error',
        'capabilities',
        'capability long-running-task declared but the task surface is missing (M43 T1)',
      ),
    );
  }
  if (manifest.task && !manifest.capabilities.includes('long-running-task')) {
    findings.push(
      finding(
        'task-surface-without-capability',
        'warning',
        'task',
        'task surface declared without the long-running-task capability',
      ),
    );
  }
  // A task surface that cannot ever alert is a dead claim (M43 T3): at least
  // one review-facing phase (waiting_review or failed) must be mapped.
  if (manifest.task) {
    const phases = new Set(manifest.task.phases.map((phase) => phase.phase));
    if (!phases.has('waiting_review') && !phases.has('failed')) {
      findings.push(
        finding(
          'task-phase-unmapped',
          'warning',
          'task.phases',
          'no task phase maps waiting_review or failed — PR-ready/failed alerts can never fire (M43 T3)',
        ),
      );
    }
  }

  return findings;
}
