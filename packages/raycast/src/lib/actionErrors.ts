import { showToast, Toast } from "@raycast/api";
import { errorCodeByCode, ProtocolErrorRejection } from "@context-braid/client";

/**
 * Coded, actionable action failures (M102 A2, `docs/milestones/M102.md`):
 * "Every action failure shows a coded, localized, actionable toast."
 *
 * Daemon error envelopes carry the M29 catalogue's (daemon-localized)
 * title/remedy; transport failures have no envelope, so they map onto the
 * generated client catalogue's E1005 entry. The toast shell itself is
 * localized by the cockpit (INV-07).
 */
export interface CodedActionFailure {
  code: number;
  /** Registry id, e.g. `E4000` — the "coded" part of the toast. */
  codeId: string;
  title: string;
  /** The actionable fix from the catalogue (or the transport fallback). */
  remedy: string;
}

/** Maps any action failure onto a coded failure for the toast. */
export function toCodedFailure(err: unknown): CodedActionFailure {
  if (err instanceof ProtocolErrorRejection) {
    const detail = err.detail;
    const catalogue = errorCodeByCode(detail.code);
    return {
      code: detail.code,
      codeId: `E${detail.code}`,
      title: detail.title ?? catalogue?.title ?? detail.message,
      remedy: detail.remedy ?? catalogue?.remedy ?? detail.message,
    };
  }
  const catalogue = errorCodeByCode(1005);
  const detail =
    err instanceof Error && err.message.length > 0
      ? err.message
      : "connection failed";
  return {
    code: catalogue?.code ?? 1005,
    codeId: catalogue?.id ?? "E1005",
    title: catalogue?.title ?? "Daemon socket unavailable",
    remedy: `${catalogue?.remedy ?? "Start the daemon with `braid daemon`."} (${detail})`,
  };
}

/**
 * Shows the coded failure as the M102 A2 toast shell (extracted from the
 * cockpit to keep the M101 A1 line budget; the title carries the registry
 * code id, the message the actionable remedy).
 */
export async function showActionFailure(err: unknown): Promise<void> {
  const failure = toCodedFailure(err);
  await showToast({
    style: Toast.Style.Failure,
    title: `${failure.codeId} · ${failure.title}`,
    message: failure.remedy,
  });
}

/**
 * The M125 T1 one-line coded failure detail (`E-code · title — remedy`),
 * for surfaces that keep their own localized failure title and need the
 * coded catalogue content as the body — never `String(err)` (A2: no raw
 * error text on screen).
 */
export function codedFailureDetail(err: unknown): string {
  const failure = toCodedFailure(err);
  return `${failure.codeId} · ${failure.title} — ${failure.remedy}`;
}
