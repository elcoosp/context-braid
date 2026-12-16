/**
 * M132 T1 (`docs/milestones/M132.md`) — adapter-declared artifact sources:
 *
 * > Adapter-declared artifact sources (links, buttons, API endpoints, code
 * > blocks with file paths, generated files lists) → normalized capture jobs;
 * > per-conversation baselines (M39); idempotency keys
 * > `(platform, conversation, artifact_id/hash)`.
 *
 * Pure data-in/data-out (INV-11: untrusted content is data): declared
 * adapter sources plus one observation in, normalized capture jobs out.
 * Nothing here touches the network or the DOM — the capture queue in the
 * extension owns the side effects.
 */
import type {
  AdapterArtifactSource,
  AdapterArtifactSourceKind,
  AdapterManifest,
} from './types.ts';

/** One page/network observation handed to the normalizer. */
export interface CaptureObservation {
  /** URLs sighted for the conversation (page links, network endpoints). */
  urls?: string[];
}

/** A normalized capture job: what to capture, identified and typed. */
export interface NormalizedCaptureJob {
  platformId: string;
  kind: AdapterArtifactSourceKind;
  /** Stable artifact identity (the normalized URL when URL-resolvable). */
  artifactId: string;
  /** The resolved URL, when the source carries one. */
  url?: string;
  /** Filename hint, when the source declares one. */
  filenamePattern?: string;
}

/**
 * The idempotency key grammar (M132 T1): `(platform, conversation,
 * artifact_id/hash)`, case/whitespace-normalized so a re-sight of one
 * artifact is the same key (INV-14: exactly-once user-visible effects).
 */
export function captureIdempotencyKey(
  platformId: string,
  conversationId: string,
  artifactId: string,
): string {
  return `${platformId.trim().toLowerCase()}|${conversationId.trim().toLowerCase()}|${artifactId.trim().toLowerCase()}`;
}

function compilePattern(raw: string): RegExp | null {
  try {
    return new RegExp(raw);
  } catch {
    // An adapter with an un-compilable pattern must have failed validation
    // earlier (validate.ts); defensively it matches nothing here (fail
    // closed, INV-11).
    return null;
  }
}

function safeUrl(raw: string): URL | null {
  try {
    return new URL(raw);
  } catch {
    return null;
  }
}

function urlMatchesRule(url: URL, rule: { hostSuffix?: string; pathPattern?: string }): boolean {
  if (rule.hostSuffix !== undefined) {
    const suffix = rule.hostSuffix.toLowerCase();
    const host = url.host.toLowerCase();
    if (host !== suffix && !host.endsWith(`.${suffix}`)) return false;
  }
  if (rule.pathPattern !== undefined) {
    const pattern = compilePattern(rule.pathPattern);
    if (!pattern) return false;
    if (!pattern.test(url.pathname)) return false;
  }
  return true;
}

/**
 * Normalizes one adapter's declared artifact sources against one
 * observation. Sources without a URL resolution (buttons, code blocks,
 * generated-file lists) surface through the extension's page-click
 * transport instead; only URL-resolvable sources become jobs here.
 */
export function normalizeCaptureJobs(
  manifest: AdapterManifest,
  observation: CaptureObservation,
): NormalizedCaptureJob[] {
  const artifacts = manifest.artifacts;
  if (!artifacts) return [];
  const platformId = manifest.id;
  const seen = new Set<string>();
  const jobs: NormalizedCaptureJob[] = [];

  const push = (kind: AdapterArtifactSourceKind, url: string, filenamePattern?: string): void => {
    const normalized = url.trim();
    if (normalized.length === 0 || seen.has(normalized)) return;
    seen.add(normalized);
    jobs.push({
      platformId,
      kind,
      artifactId: normalized,
      url: normalized,
      ...(filenamePattern === undefined ? {} : { filenamePattern }),
    });
  };

  // Legacy declared rules (M33 T1 `urlRules` + `allowedDownloadHosts`) are
  // artifact sources too: they keep normalizing for every adapter shipped
  // before M132, byte-compatible. Every resolved URL must sit on the
  // allow-listed host set (INV-09: least privilege).
  const hostRules = Array.isArray(artifacts.allowedDownloadHosts)
    ? artifacts.allowedDownloadHosts
    : [];
  const urlRules = Array.isArray(artifacts.urlRules) ? artifacts.urlRules : [];
  const hostAllowed = (url: URL): boolean => {
    if (urlRules.length > 0) return urlRules.some((rule) => urlMatchesRule(url, rule));
    return hostRules.some((host) => {
      const suffix = host.toLowerCase();
      const target = url.host.toLowerCase();
      return target === suffix || target.endsWith(`.${suffix}`);
    });
  };
  const hasDeclaredHosts = urlRules.length > 0 || hostRules.length > 0;
  for (const raw of observation.urls ?? []) {
    const url = safeUrl(raw);
    if (!url || !hasDeclaredHosts || !hostAllowed(url)) continue;
    push('api_endpoint', url.toString());
  }

  // Explicit M132 `sources` declarations narrow and extend the above; a
  // declaration never widens the host set the verifier enforces. A `blob:`
  // URL is the page's own generated file — it has no host, so the host
  // allow-list can never admit it; it normalizes only through an explicitly
  // declared `generated_files` source whose `urlPattern` matched (M132 T3:
  // the in-page fetch + chunked relay transport; INV-09 least privilege
  // stays data, never widened by the legacy rules).
  const sources = Array.isArray(artifacts.sources) ? artifacts.sources : [];
  for (const source of sources) {
    if (source.urlPattern === undefined) continue;
    const pattern = compilePattern(source.urlPattern);
    if (!pattern) continue;
    const blobThroughGeneratedFiles = source.kind === 'generated_files';
    for (const raw of observation.urls ?? []) {
      const trimmed = raw.trim();
      if (trimmed.length === 0 || !pattern.test(trimmed)) continue;
      const url = safeUrl(trimmed);
      if (!url) continue;
      if (url.protocol === 'blob:') {
        if (!blobThroughGeneratedFiles) continue;
      } else if (!hostAllowed(url)) {
        continue;
      }
      push(source.kind, url.toString(), source.filenamePattern);
    }
  }

  return jobs;
}
