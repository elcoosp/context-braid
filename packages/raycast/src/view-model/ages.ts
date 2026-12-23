import { i18n } from "../i18n";

/**
 * Age formatting view-models (M101 T1/T2 — extracted from the cockpit, M101
 * T4: behaviour identical). Both formatters take the current time as an
 * explicit parameter so they stay deterministic (M24: fakes, not sleeps);
 * the components pass `Date.now()`.
 */

/** `just now` / `1m ago` / `1h ago` for a millisecond timestamp; `""` when missing or in the future. */
export function formatRelativeAge(
  updatedAtMs: number,
  nowMs: number = Date.now(),
): string {
  if (!updatedAtMs || updatedAtMs <= 0) return "";
  const diffSec = Math.max(0, Math.floor((nowMs - updatedAtMs) / 1000));
  if (diffSec < 60)
    return i18n._({
      id: "xOTzt5",
      message: "just now",
    });
  const mins = Math.floor(diffSec / 60);
  if (mins < 60)
    return i18n._({
      id: "Mq2B8E",
      message: "{mins}m ago",
      values: {
        mins: mins,
      },
    });
  const hrs = Math.floor(mins / 60);
  return i18n._({
    id: "wXO4Tg",
    message: "{hrs}h ago",
    values: {
      hrs: hrs,
    },
  });
}

/** `just now` / `2m ago` / `2h ago` / `2d ago` for a unix-second timestamp; `""` when missing. */
export function formatCommitAge(
  unixSec: number,
  nowSec: number = Date.now() / 1000,
): string {
  if (!unixSec || unixSec <= 0) return "";
  const diffSec = Math.max(0, Math.floor(nowSec - unixSec));
  if (diffSec < 60)
    return i18n._({
      id: "xOTzt5",
      message: "just now",
    });
  const mins = Math.floor(diffSec / 60);
  if (mins < 60)
    return i18n._({
      id: "Mq2B8E",
      message: "{mins}m ago",
      values: {
        mins: mins,
      },
    });
  const hrs = Math.floor(mins / 60);
  if (hrs < 24)
    return i18n._({
      id: "wXO4Tg",
      message: "{hrs}h ago",
      values: {
        hrs: hrs,
      },
    });
  const days = Math.floor(hrs / 24);
  return i18n._({
    id: "LPAv9E",
    message: "{days}d ago",
    values: {
      days: days,
    },
  });
}

/** Collapses the user's home directory prefix to `~/` for the detail pane. */
export function shortenHomePath(fullPath: string): string {
  return fullPath.replace(/^\/Users\/[^/]+/, "~");
}
