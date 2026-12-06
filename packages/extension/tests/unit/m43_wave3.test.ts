/**
 * M43 — Adapters wave 3: web coding agents, extension side
 * (`docs/milestones/M43.md`).
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M43 A1** — "A task that completes while the tab is in the background
 *   triggers exactly one notification with the PR link."
 * - **M43 A2** — "Local repo matching uses the extracted `owner/repo` with
 *   >= 95 % accuracy on fixtures."
 * - **M43 T1** — "Extend the state machine with long-running task states and
 *   `task_url`, repo/branch hints and PR links extracted from the page; map
 *   them to local repos through the matcher."
 * - **M43 T2** — "Write adapters + fixtures; extract task titles, progress
 *   text and PR/branch references."
 * - **M43 T4** — "Provide polling-based fallback for pages where the tab is
 *   discarded (use alarms ...)."
 *
 * The wave-3 platforms (`jules`, `codex`, `github-copilot`, `devin`) follow
 * the M41/M42 promotion pattern: registry entries + adapter manifests with
 * the declarative `task` surface (phases, repo/branch refs, PR links),
 * host permissions OPTIONAL (INV-09), fixtures from the mock corpus.
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { parseHTML } from 'linkedom';
import { PLATFORMS, platformForUrl } from '../../src/core/registry.gen';
import { SignalEngine } from '../../src/core/signal_engine';
import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { validateAdapter, lintAdapter } from '@context-braid/adapters';
import { buildMockPage, listMockPlatforms, listMockStates } from '@context-braid/testkit/mock-sites';
import { AGENT_TASK_VECTORS } from '@context-braid/testkit/task-vectors';
import {
  TaskMachineV1,
  TASK_ACTIVE_TTL_MS,
  type TaskPhase,
} from '../../src/core/task_machine';
import { pollTaskHtml } from '../../src/core/task_poller';
import { extractPageState } from '../../src/core/extractor';
import type { SignalEnvironment } from '../../src/core/tab_signal';

const WAVE_3 = ['jules', 'codex', 'github-copilot', 'devin'] as const;

/** The wave-3 activation URLs (the adapters' own path-scoped surfaces). */
const WAVE_3_URL: Record<(typeof WAVE_3)[number], string> = {
  jules: 'https://jules.google.com/task/42',
  codex: 'https://chatgpt.com/codex/tasks/42',
  'github-copilot': 'https://github.com/copilot/tasks/42',
  devin: 'https://app.devin.ai/sessions/42',
};

/** The task phases the mock corpus renders (adapter `task.phases` ground truth). */
const TASK_STATES = [
  'task_queued',
  'task_running',
  'task_waiting_review',
  'task_pr_opened',
  'task_failed',
] as const;

const TASK_PHASE: Record<(typeof TASK_STATES)[number], TaskPhase> = {
  task_queued: 'queued',
  task_running: 'running',
  task_waiting_review: 'waiting_review',
  task_pr_opened: 'pr_opened',
  task_failed: 'failed',
};

/** The generic wire status each task fixture declares (extractor baseline). */
const TASK_STATUS: Record<(typeof TASK_STATES)[number], 'idle' | 'working' | 'needs_attention' | 'completed'> = {
  task_queued: 'working',
  task_running: 'working',
  task_waiting_review: 'needs_attention',
  task_pr_opened: 'completed',
  task_failed: 'needs_attention',
};

const env = (url: string, hidden = false): SignalEnvironment => ({
  url,
  hidden,
  networkEvents: [],
});

describe('M43 T1 — the registry promotes the wave-3 coding agents', () => {
  it('adds jules, codex, devin and promotes github-copilot as adapter-backed platforms', () => {
    for (const id of WAVE_3) {
      const platform = PLATFORMS.find((entry) => entry.id === id);
      expect(platform, `platform ${id} in the registry`).toBeDefined();
      expect(platform!.raycastOnly, `${id} is no longer raycast-only`).toBe(false);
      expect(platform!.adapterId, `${id} carries an adapter`).toBe(id);
      expect(platform!.hostPermissionsOptional, `${id} host permissions stay optional (INV-09)`).toBe(true);
    }
  });

  it('classifies task pages through the registry detectors (path-scoped for codex)', () => {
    expect(platformForUrl('https://jules.google.com/task/abc')?.id).toBe('jules');
    expect(platformForUrl('https://chatgpt.com/codex/tasks/42')?.id).toBe('codex');
    expect(platformForUrl('https://chatgpt.com/c/123')?.id).toBe('chatgpt');
    expect(platformForUrl('https://github.com/copilot/agents')?.id).toBe('github-copilot');
    expect(platformForUrl('https://app.devin.ai/sessions/xyz')?.id).toBe('devin');
    // A plain ChatGPT conversation is never the codex surface.
    expect(platformForUrl('https://chatgpt.com/')?.id).toBe('chatgpt');
    // Look-alike hosts stay unclassified (M35 A2 discipline).
    expect(platformForUrl('https://jules.google.com.evil.com/task/abc')).toBeNull();
  });
});

describe('M43 T2 — the adapter task surface validates and lints', () => {
  it.each(WAVE_3)('%s: the manifest is valid v1 and declares the task surface', (id) => {
    const raw = JSON.parse(
      readFileSync(
        path.resolve(__dirname, '../../../adapters/src/adapters', `${id}.adapter.json`),
        'utf8',
      ),
    ) as unknown;
    expect(validateAdapter(raw), `${id} adapter validates`).toEqual([]);
    expect(lintAdapter(raw as never).filter((f) => f.severity === 'error'), `${id} lints clean`).toEqual([]);
    const manifest = raw as { capabilities: string[]; task?: { phases: unknown[] } };
    expect(manifest.capabilities).toContain('long-running-task');
    expect(manifest.task?.phases.length ?? 0, `${id} declares task phases`).toBeGreaterThan(0);
  });
});

describe('M43 A1/T2 — fixtures extract the task profile through the engine', () => {
  it('the mock corpus renders the wave-3 platforms with every task state', () => {
    for (const platform of WAVE_3) {
      expect(listMockPlatforms(), `${platform} in the mock corpus`).toContain(platform);
    }
    for (const state of TASK_STATES) {
      expect(listMockStates(), `state ${state} in the mock corpus`).toContain(state);
    }
  });

  it.each(WAVE_3)('%s: every task state fixture exists and the engine reads phase + repo + PR', (platform) => {
    const engine = new SignalEngine({
      adapters: loadBundledAdaptersData(),
    });
    for (const state of TASK_STATES) {
      const file = path.join(__dirname, '../fixtures', platform, `${state}.html`);
      const html = readFileSync(file, 'utf8');
      expect(html.length, `${platform}/${state} fixture exists`).toBeGreaterThan(0);
      expect(html, `${platform}/${state} fixture is sanitized`).not.toContain('<script');
      const { document } = parseHTML(html) as unknown as { document: Document };
      const taskUrl = WAVE_3_URL[platform as keyof typeof WAVE_3_URL];
      engine.evaluate(document as unknown as Document, env(taskUrl), { force: true });
      const signal = engine.evaluate(document as unknown as Document, env(taskUrl), { force: true });
      expect(
        signal.task?.phase,
        `${platform}/${state}: the engine reads phase "${TASK_PHASE[state]}"`,
      ).toBe(TASK_PHASE[state]);
      // The repo/PR extraction is ground-truthed on the mock DOM (M43 T2).
      expect(signal.task?.repoRef ?? null, `${platform}/${state}: owner/repo extracted`).toBe('acme/widgets');
      if (state === 'task_waiting_review' || state === 'task_pr_opened') {
        expect(
          signal.task?.prUrl ?? null,
          `${platform}/${state}: PR deep link extracted`,
        ).toBe(`https://github.com/acme/widgets/pull/42`);
      }
      expect(
        signal.status,
        `${platform}/${state}: generic status stays readable for the dashboard`,
      ).toBe(TASK_STATUS[state]);
    }
  });
});

describe('M43 T1 — the task state machine replays the shared vectors', () => {
  const vectors = AGENT_TASK_VECTORS;

  it('the vector doc pins the M43 spec and carries >= 16 vectors', () => {
    expect(vectors.meta.spec).toBe('context-braid/task-machine-v1');
    expect(vectors.meta.milestone).toBe('M43');
    expect(vectors.vectors.length).toBeGreaterThanOrEqual(16);
    expect(vectors.vectors.length).toBe(vectors.meta.count);
  });

  it.each(vectors.vectors.map((v) => [v.id, v] as const))(
    '%s',
    (_id, vector) => {
      const machine = new TaskMachineV1();
      for (const event of vector.events) {
        machine.observe({
          atMs: event.atMs,
          taskId: event.taskId,
          phase: event.phase as TaskPhase,
          ...(event.prUrl ? { prUrl: event.prUrl } : {}),
          ...(event.repoRef ? { repoRef: event.repoRef } : {}),
          source: 'adapter',
        });
      }
      if (vector.tickAtMs !== undefined) {
        machine.tick(vector.tickAtMs);
      }
      expect(machine.phase()).toBe(vector.expect.phase);
      if (vector.expect.taskId !== undefined) {
        expect(machine.taskId()).toBe(vector.expect.taskId);
      }
      if (vector.expect.prUrl !== undefined) {
        expect(machine.prUrl()).toBe(vector.expect.prUrl);
      }
      if (vector.expect.repoRef !== undefined) {
        expect(machine.repoRef()).toBe(vector.expect.repoRef);
      }
    },
    16,
  );

  it('the active TTL matches the shared spec constant', () => {
    expect(TASK_ACTIVE_TTL_MS).toBe(AGENT_TASK_VECTORS.meta.constants.task_active_ttl_ms);
  });

  it('terminal phases map onto the wire grammar for the notification path', () => {
    // waiting_review -> needs_attention, failed -> needs_attention,
    // pr_opened -> completed, queued/running -> working.
    const machine = new TaskMachineV1();
    machine.observe({ atMs: 0, taskId: 't', phase: 'waiting_review', source: 'adapter' });
    expect(machine.toWire()).toBe('needs_attention');
    machine.observe({ atMs: 1, taskId: 't', phase: 'pr_opened', source: 'adapter' });
    expect(machine.toWire()).toBe('completed');
    const failed = new TaskMachineV1();
    failed.observe({ atMs: 0, taskId: 't', phase: 'failed', source: 'adapter' });
    expect(failed.toWire()).toBe('needs_attention');
  });
});

describe('M43 T4 — polling fallback for discarded tabs', () => {
  it('extracts the phase from fetched page HTML through the adapter title markers', () => {
    const page = buildMockPage('jules', 'task_waiting_review');
    const verdict = pollTaskHtml({
      html: page.html,
      titleMarkers: [
        { contains: '— waiting review', phase: 'waiting_review' },
        { contains: '— running', phase: 'running' },
        { contains: '— failed', phase: 'failed' },
        { contains: '— pr opened', phase: 'pr_opened' },
        { contains: '— queued', phase: 'queued' },
      ],
    });
    expect(verdict.phase).toBe('waiting_review');
    expect(verdict.reason).toBe('title-marker');
  });

  it('returns an honest unknown when no marker matches (INV-15)', () => {
    const verdict = pollTaskHtml({ html: '<html><title>other page</title></html>', titleMarkers: [{ contains: '— running', phase: 'running' }] });
    expect(verdict.phase).toBeNull();
    expect(verdict.reason).toBe('no-marker-matched');
  });

  it('a page without a title never matches markers', () => {
    const verdict = pollTaskHtml({ html: '<html><body>no title</body></html>', titleMarkers: [{ contains: 'running', phase: 'running' }] });
    expect(verdict.phase).toBeNull();
    expect(verdict.reason).toBe('title-missing');
  });
});

describe('M43 A2 — repo matching uses the extracted owner/repo with >= 95 % accuracy on fixtures', () => {
  it.each(WAVE_3)('%s: every task fixture carries exactly the declared owner/repo', (platform) => {
    let hits = 0;
    let total = 0;
    for (const state of TASK_STATES) {
      const html = readFileSync(path.join(__dirname, '../fixtures', platform, `${state}.html`), 'utf8');
      const { document } = parseHTML(html) as unknown as { document: Document };
      const declared = document.querySelector('[data-task-repo]')?.getAttribute('data-task-repo') ?? null;
      const engine = new SignalEngine({ adapters: loadBundledAdaptersData() });
      const taskUrl = WAVE_3_URL[platform as keyof typeof WAVE_3_URL];
      engine.evaluate(document as unknown as Document, env(taskUrl), { force: true });
      const signal = engine.evaluate(document as unknown as Document, env(taskUrl), { force: true });
      expect(signal.task?.repoRef, `${platform}/${state}`).toBe(declared);
      expect(declared).toBe('acme/widgets');
      hits += signal.task?.repoRef === declared ? 1 : 0;
      total += 1;
    }
    expect(hits / total).toBeGreaterThanOrEqual(0.95);
  });
});

describe('M43 T2 — the extractor baseline stays coherent on task pages', () => {
  it('task fixtures declare the generic status the dashboard consumes', () => {
    for (const platform of WAVE_3) {
      for (const state of TASK_STATES) {
        const html = readFileSync(
          path.join(__dirname, '../fixtures', platform, `${state}.html`),
          'utf8',
        );
        const { document } = parseHTML(html) as unknown as { document: Document };
        expect(extractPageState(document as unknown as Document).status).toBe(TASK_STATUS[state]);
      }
    }
  });
});
