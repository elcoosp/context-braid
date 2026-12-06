/**
 * M43 T4 (`docs/milestones/M43.md`) — the polling fallback for discarded
 * task tabs: "Provide polling-based fallback for pages where the tab is
 * discarded (use alarms ...)". When an MV3 discard kills the content
 * script, the background worker fetches the task page itself and reads the
 * adapter's declarative `task.poll.titleMarkers` off the `<title>` — pure
 * data, no DOM parser in the worker (the worker has no `DOMParser`).
 *
 * The extraction is a pure function over the fetched HTML; the worker wires
 * a `fetch` seam and feeds the verdict into the per-tab task machine. No
 * marker match is an honest `null` verdict (INV-15) — never a guessed phase.
 */

/** One adapter-declared title marker (M43 T4 data surface). */
export interface TaskPollMarker {
  /** Substring looked for in the fetched page's `<title>`. */
  contains: string;
  /** The phase the marker maps to. */
  phase: 'queued' | 'running' | 'waiting_review' | 'pr_opened' | 'failed';
}

/** The pure poll verdict: a phase or an honest miss reason. */
export interface TaskPollVerdict {
  /** The matched phase, or null when nothing matched. */
  phase: 'queued' | 'running' | 'waiting_review' | 'pr_opened' | 'failed' | null;
  /** Why the verdict came out: which seam decided it. */
  reason: 'title-marker' | 'no-marker-matched' | 'title-missing';
}

/** Extracts the `<title>` of an HTML document without a DOM parser. */
function extractTitle(html: string): string | null {
  const match = /<title[^>]*>([\s\S]*?)<\/title>/i.exec(html);
  return match === null ? null : (match[1] ?? '').trim();
}

/**
 * Reads the declared title markers off fetched task-page HTML (M43 T4).
 * Pure: the worker supplies the HTML from its `fetch` seam and feeds the
 * verdict into the task machine. The first matching marker wins; markers
 * are matched case-insensitively against the page title.
 */
export function pollTaskHtml(input: {
  html: string;
  titleMarkers: readonly TaskPollMarker[];
}): TaskPollVerdict {
  const title = extractTitle(input.html);
  if (title === null) {
    return { phase: null, reason: 'title-missing' };
  }
  const lower = title.toLowerCase();
  for (const marker of input.titleMarkers) {
    if (lower.includes(marker.contains.toLowerCase())) {
      return { phase: marker.phase, reason: 'title-marker' };
    }
  }
  return { phase: null, reason: 'no-marker-matched' };
}
