import { buildAdapterHealthReport } from "@context-braid/adapters";
import type { AdapterHealth, TabContextPayload } from "@context-braid/client";
import { PLATFORMS } from "../registry.gen";

/**
 * The M37 broken-adapter report payload (M101 T2 — the pure payload builder
 * extracted from the cockpit action so the action stays a thin shell). The
 * report is prepared locally and copied for the user to review — nothing is
 * sent anywhere automatically (INV-08, INV-11).
 */
export function buildAdapterReportPayload(
  health: AdapterHealth,
  tab: Pick<TabContextPayload, "url">,
): string {
  const report = buildAdapterHealthReport({
    adapterId: health.adapter_id,
    adapterName:
      PLATFORMS.find((platform) => platform.adapterId === health.adapter_id)
        ?.displayName ?? health.adapter_id,
    state: health.state,
    failedChecks: health.failed_checks,
    url: tab.url,
    generatedAtMs: Date.now(),
    extensionVersion: "context-braid/raycast",
  });
  return `${report.draft.title}\n\n${report.draft.body}\n\n\`\`\`json\n${JSON.stringify(report.fixture, null, 2)}\n\`\`\``;
}
