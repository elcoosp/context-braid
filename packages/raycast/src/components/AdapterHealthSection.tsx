import {
  ActionPanel,
  Clipboard,
  Icon,
  showToast,
  Toast,
  Action,
} from "@raycast/api";
import type { TabContextPayload } from "@context-braid/client";
import { i18n } from "../i18n";
import { buildAdapterReportPayload } from "../lib/adapterReport";

/**
 * The M37 adapter-health section of the per-session actions (extracted from
 * `ActionsPanel` to keep the M101 A1 line budget). The report is copied for
 * the user to review — nothing is sent anywhere automatically (INV-08,
 * INV-11).
 */
export function AdapterHealthSection({ tab }: { tab: TabContextPayload }) {
  if (!tab.adapter_health || tab.adapter_health.state === "ok") return null;
  return (
    <ActionPanel.Section
      title={i18n._({
        id: "m37ReportSection",
        message: "Adapter Health",
      })}
    >
      <Action
        title={i18n._({
          id: "m37ReportAction",
          message: "Copy Broken-Adapter Report",
        })}
        icon={Icon.WrenchScrewdriver}
        onAction={async () => {
          // M37 T2: the report is copied for the user to review — nothing
          // is sent anywhere automatically (INV-08, INV-11).
          const health = tab.adapter_health;
          if (!health) return;
          const payload = buildAdapterReportPayload(health, tab);
          await Clipboard.copy(payload);
          await showToast({
            style: Toast.Style.Success,
            title: i18n._({
              id: "m37CopiedToast",
              message: "Report copied — review before sending",
            }),
          });
        }}
      />
    </ActionPanel.Section>
  );
}
