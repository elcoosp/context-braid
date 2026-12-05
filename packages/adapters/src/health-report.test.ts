import { describe, expect, it } from 'vitest';
import {
  buildAdapterHealthReport,
  sanitizeAdapterHealthReport,
} from './health-report.ts';

/**
 * M37 — adapter health checks and selector-rot detection
 * (`docs/milestones/M37.md`).
 *
 * The acceptance criteria pinned here, quoted from the roadmap:
 *
 * - **T2** "…a one-click 'Report broken adapter' that prepares a sanitized
 *   fixture + issue draft (user reviewed)."
 * - **A2** "Report flow produces a sanitized fixture containing no user
 *   prompts (scanner test)."
 * - **INV-11/INV-08** — the report is user-reviewed data, never auto-sent;
 *   nothing in it can carry conversation content.
 */

const HEALTH = {
  adapterId: 'zai',
  adapterName: 'Z.ai',
  state: 'blind' as const,
  failedChecks: ['prompt-bubble'],
  url: 'https://chat.z.ai/c/abc123?x=secret-token',
  generatedAtMs: 1_760_000_000_000,
  extensionVersion: '0.3.0',
};

describe('M37 T2 — the report flow prepares a sanitized fixture + issue draft', () => {
  it('builds a report with a markdown issue draft and a machine-readable fixture', () => {
    const report = buildAdapterHealthReport(HEALTH);
    expect(report.draft.title).toContain('zai');
    expect(report.draft.title).toContain('blind');
    expect(report.draft.body).toContain('adapter-health:blind');
    expect(report.draft.body).toContain('prompt-bubble');
    expect(report.fixture.adapterId).toBe('zai');
    expect(report.fixture.state).toBe('blind');
    expect(report.fixture.format).toBe('context-braid/adapter-health-report');
  });

  it('strips query strings and paths so no conversation identity leaks', () => {
    const report = buildAdapterHealthReport(HEALTH);
    expect(report.draft.body).toContain('chat.z.ai');
    expect(report.draft.body).not.toContain('/c/abc123');
    expect(report.draft.body).not.toContain('secret-token');
  });

  it('scanner: user prompt content passed as page context never reaches the report', () => {
    // The scanner test (A2): any user-content fields handed to the builder
    // are dropped, so the report cannot carry prompts even by accident.
    const report = buildAdapterHealthReport({
      ...HEALTH,
      pageContext: 'Fixture prompt for zai — my secret API key and the answer',
    });
    const serialized = JSON.stringify(report);
    expect(serialized).not.toContain('Fixture prompt for zai');
    expect(serialized).not.toContain('secret API key');
    expect(serialized).not.toContain('pageContext');
  });

  it('sanitizeAdapterHealthReport caps the failed-check list (INV-13)', () => {
    const many = Array.from({ length: 64 }, (_unused, index) => `check-${index}`);
    const sanitized = sanitizeAdapterHealthReport({ ...HEALTH, failedChecks: many });
    expect(sanitized.failedChecks.length).toBeLessThanOrEqual(16);
    expect(sanitized.failedChecks[0]).toBe('check-0');
  });
});
