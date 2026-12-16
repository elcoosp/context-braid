/**
 * M132 T1 (`docs/milestones/M132.md`) — adapter-declared artifact sources:
 *
 * > **T1.** Adapter-declared artifact sources (links, buttons, API endpoints,
 * > code blocks with file paths, generated files lists) → normalized capture
 * > jobs; per-conversation baselines (M39); idempotency keys
 * > `(platform, conversation, artifact_id/hash)`.
 *
 * The normalizer is pure data-in/data-out (INV-11): declared sources and an
 * observation in, normalized capture jobs out. Adapters without any declared
 * source normalize zero jobs (their behaviour is unchanged).
 */
import { describe, expect, it } from 'vitest';
import type { AdapterManifest } from './types.ts';
import {
  captureIdempotencyKey,
  normalizeCaptureJobs,
  type CaptureObservation,
} from './capture.ts';

function manifestWith(
  artifacts: Record<string, unknown> | undefined,
): AdapterManifest {
  return {
    format: 'context-braid.adapter/v1',
    formatVersion: '1.0.0',
    id: 'test-platform',
    name: 'Test Platform',
    urls: [{ match: 'https://*.test-platform.test/*' }],
    capabilities: ['dom-state', 'zip-download'],
    status: { idle: { when: { dom: { selector: 'body', state: 'exists' } } } },
    ...(artifacts === undefined ? {} : { artifacts }),
  } as unknown as AdapterManifest;
}

describe('captureIdempotencyKey (M132 T1)', () => {
  it('builds (platform, conversation, artifact_id) keys', () => {
    expect(
      captureIdempotencyKey('zai', 'chat-42', 'https://z.ai/api/a.zip'),
    ).toBe('zai|chat-42|https://z.ai/api/a.zip');
  });

  it('normalizes case and surrounding whitespace so a re-sight is the same key', () => {
    expect(captureIdempotencyKey('Zai ', ' Chat ', ' HTTPS://Z.AI/API/a.zip ')).toBe(
      'zai|chat|https://z.ai/api/a.zip',
    );
  });
});

describe('normalizeCaptureJobs (M132 T1)', () => {
  it('normalizes urlRules into api-endpoint capture jobs', () => {
    const manifest = manifestWith({
      allowedDownloadHosts: ['z.ai'],
      urlRules: [{ hostSuffix: 'z.ai', pathPattern: '^/api/.*\\.zip$' }],
    });
    const observation: CaptureObservation = {
      urls: ['https://z.ai/api/v1/files/task.zip?sig=abc'],
    };
    const jobs = normalizeCaptureJobs(manifest, observation);
    expect(jobs).toHaveLength(1);
    expect(jobs[0]).toMatchObject({
      platformId: 'test-platform',
      kind: 'api_endpoint',
      url: 'https://z.ai/api/v1/files/task.zip?sig=abc',
      artifactId: 'https://z.ai/api/v1/files/task.zip?sig=abc',
    });
  });

  it('normalizes explicit declared sources; one URL is one artifact (exactly-once)', () => {
    const manifest = manifestWith({
      allowedDownloadHosts: ['files.test-platform.test'],
      sources: [
        { kind: 'api_endpoint', urlPattern: '^https?://[^\\s]+\\.zip(\\?|$)' },
        { kind: 'link', selector: 'a[download$=".zip"]', urlPattern: '\\.zip' },
      ],
    });
    const jobs = normalizeCaptureJobs(manifest, {
      urls: ['https://files.test-platform.test/out.zip'],
    });
    // Two declared sources sight the same artifact — the idempotency key is
    // the artifact, so exactly one job is emitted (INV-14).
    expect(jobs).toHaveLength(1);
    expect(jobs[0]).toMatchObject({
      kind: 'api_endpoint',
      artifactId: 'https://files.test-platform.test/out.zip',
    });
  });

  it('never emits a job for a URL the declared rules do not cover (INV-09)', () => {
    const manifest = manifestWith({
      allowedDownloadHosts: ['z.ai'],
      urlRules: [{ hostSuffix: 'z.ai', pathPattern: '^/api/.*\\.zip$' }],
    });
    const jobs = normalizeCaptureJobs(manifest, {
      urls: [
        'https://evil.example/api/task.zip',
        'https://z.ai/home/page',
        'not a url',
      ],
    });
    expect(jobs).toHaveLength(0);
  });

  it('deduplicates repeated sightings of one artifact in a single pass', () => {
    const manifest = manifestWith({
      allowedDownloadHosts: ['z.ai'],
      urlRules: [{ hostSuffix: 'z.ai', pathPattern: '^/api/.*\\.zip$' }],
    });
    const jobs = normalizeCaptureJobs(manifest, {
      urls: [
        'https://z.ai/api/task.zip',
        'https://z.ai/api/task.zip',
        'https://z.ai/api/task.zip?x=1',
      ],
    });
    expect(jobs).toHaveLength(2);
  });

  it('returns zero jobs for an adapter without declared artifact sources', () => {
    const jobs = normalizeCaptureJobs(manifestWith(undefined), {
      urls: ['https://z.ai/api/task.zip'],
    });
    expect(jobs).toHaveLength(0);
  });
});

// M132 T3 (`docs/milestones/M132.md`) — the blob-URL transport:
// > **T3.** Choose transport per artifact: browser `downloads` API for
// > URLs, in-page fetch + chunked relay for blob URLs, daemon-side fetch
// > only for allow-listed hosts with user consent.
//
// A `blob:` URL is the agent page's own generated file (no host, so the
// host allow-list can never admit it). It normalizes only through an
// explicitly declared `generated_files` source whose `urlPattern` matches
// — least privilege stays data (INV-09), never widened by the legacy rules.
describe('M132 T3 — blob URLs normalize through declared generated-file sources', () => {
  const BLOB = 'blob:https://chat.z.ai/9f2c-4f18-8b7e-task-zip';

  it('normalizes a blob URL a declared generated_files source names', () => {
    const manifest = manifestWith({
      allowedDownloadHosts: ['z.ai'],
      sources: [{ kind: 'generated_files', urlPattern: '^blob:https://chat\\.z\\.ai/' }],
    });
    const jobs = normalizeCaptureJobs(manifest, { urls: [BLOB] });
    expect(jobs).toHaveLength(1);
    expect(jobs[0]?.kind).toBe('generated_files');
    expect(jobs[0]?.url).toBe(BLOB);
    expect(jobs[0]?.artifactId).toBe(BLOB);
  });

  it('returns zero jobs for a blob URL no declared source names', () => {
    const manifest = manifestWith({ allowedDownloadHosts: ['z.ai'] });
    expect(normalizeCaptureJobs(manifest, { urls: [BLOB] })).toHaveLength(0);
  });

  it('never widens the legacy host rules to admit a blob URL', () => {
    const manifest = manifestWith({
      allowedDownloadHosts: ['z.ai'],
      urlRules: [{ hostSuffix: 'z.ai', pathPattern: '^/api/.*\\.zip$' }],
    });
    expect(normalizeCaptureJobs(manifest, { urls: [BLOB] })).toHaveLength(0);
  });

  it('keeps https sources and blob sources side by side', () => {
    const manifest = manifestWith({
      allowedDownloadHosts: ['z.ai'],
      urlRules: [{ hostSuffix: 'z.ai', pathPattern: '^/api/.*\\.zip$' }],
      sources: [{ kind: 'generated_files', urlPattern: '^blob:https://chat\\.z\\.ai/' }],
    });
    const jobs = normalizeCaptureJobs(manifest, {
      urls: ['https://z.ai/api/task.zip', BLOB],
    });
    expect(jobs).toHaveLength(2);
    expect(jobs.map((job) => job.kind).sort()).toEqual(['api_endpoint', 'generated_files']);
  });
});
