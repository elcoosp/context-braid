/**
 * M37 T2 — the "Report broken adapter" flow (`docs/milestones/M37.md`):
 * "a one-click 'Report broken adapter' that prepares a sanitized fixture +
 * issue draft (user reviewed)."
 *
 * The report is prepared locally and handed to the user (clipboard) — never
 * sent anywhere by itself (INV-08: zero telemetry; INV-11: page content is
 * data). The sanitizer is the contract: conversation identity (URL path,
 * query strings) and any user-content field are dropped, so the fixture can
 * never carry prompts even when a caller passes them by accident (A2
 * scanner test).
 */

/** The adapter health grammar (M37 T1): `ok | degraded | blind`. */
export type AdapterHealthReportState = 'ok' | 'degraded' | 'blind';

/** Cap on the failed-check list so a runaway page cannot bloat the report (INV-13). */
export const MAX_REPORT_FAILED_CHECKS = 16;

export interface AdapterHealthReportInput {
  /** Canonical platform id (`zai`, `gemini`, …). */
  adapterId: string;
  /** Human-readable product name. */
  adapterName: string;
  /** The computed health state. */
  state: AdapterHealthReportState;
  /** Ids of the canary checks that failed. */
  failedChecks: string[];
  /** The page URL the rot was seen on (reduced to its host). */
  url: string;
  /** When the report was prepared (epoch ms). */
  generatedAtMs: number;
  /** The extension/runtime version that observed the rot. */
  extensionVersion: string;
  /**
   * Optional page context. Accepted so callers can pass whatever they have;
   * ALWAYS dropped by the sanitizer (A2: the fixture contains no user
   * prompts — the scanner test pins this).
   */
  pageContext?: string;
}

/** The sanitized, machine-readable fixture inside a report. */
export type AdapterHealthReport = {
  /** Literal marker — self-describing data (INV-11). */
  format: 'context-braid/adapter-health-report';
  adapterId: string;
  adapterName: string;
  state: AdapterHealthReportState;
  failedChecks: string[];
  /** The page host only — path and query are never included. */
  host: string;
  generatedAtMs: number;
  extensionVersion: string;
};

/** Extracts just the https host from a URL; unusable URLs reduce to ''. */
function hostOnly(rawUrl: string): string {
  try {
    const parsed = new URL(rawUrl);
    return parsed.protocol === 'https:' ? parsed.host : '';
  } catch {
    return '';
  }
}

/**
 * The sanitizer (M37 A2): drops user content, reduces the URL to its host
 * and caps the failed-check list.
 */
export function sanitizeAdapterHealthReport(input: AdapterHealthReportInput): AdapterHealthReport {
  const failedChecks = input.failedChecks.slice(0, MAX_REPORT_FAILED_CHECKS);
  return {
    format: 'context-braid/adapter-health-report',
    adapterId: input.adapterId,
    adapterName: input.adapterName,
    state: input.state,
    failedChecks,
    host: hostOnly(input.url),
    generatedAtMs: input.generatedAtMs,
    extensionVersion: input.extensionVersion,
  };
}

export interface AdapterHealthReportDraft {
  /** One-line GitHub issue title. */
  title: string;
  /** Markdown issue body the user reviews before sending anywhere. */
  body: string;
}

export interface AdapterHealthReportBundle {
  /** The reviewed markdown draft. */
  draft: AdapterHealthReportDraft;
  /** The sanitized fixture (attach as JSON to the issue). */
  fixture: AdapterHealthReport;
}

/**
 * Builds the user-reviewed report bundle: a markdown issue draft plus the
 * sanitized fixture. Nothing is sent anywhere by this module (INV-08).
 */
export function buildAdapterHealthReport(input: AdapterHealthReportInput): AdapterHealthReportBundle {
  const fixture = sanitizeAdapterHealthReport(input);
  const title = `[adapter-canary] ${fixture.adapterId}: ${fixture.state}`;
  const lines = [
    '### Adapter health report',
    '',
    `- **Reason code:** \`adapter-health:${fixture.state}\``,
    `- **Adapter:** ${fixture.adapterId} (${fixture.adapterName})`,
    `- **State:** \`${fixture.state}\``,
    `- **Failed canary checks:** ${
      fixture.failedChecks.length > 0
        ? fixture.failedChecks.map((check) => `\`${check}\``).join(', ')
        : '(none)'
    }`,
    `- **Page host:** ${fixture.host || '(unavailable)'}`,
    `- **Runtime version:** ${fixture.extensionVersion}`,
    `- **Observed at:** ${new Date(fixture.generatedAtMs).toISOString()}`,
    '',
    '_Prepared locally by ContextBraid and reviewed by you before sending; the fixture contains no conversation content (M37 A2)._',
  ];
  return { draft: { title, body: lines.join('\n') }, fixture };
}
