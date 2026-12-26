import "./i18n";
import { i18n } from "./i18n";
import { SHORTCUT_MAP } from "./shortcutMap.gen";
import { useEffect, useState } from "react";
import {
  Action,
  ActionPanel,
  Icon,
  LaunchType,
  List,
  launchCommand,
  showToast,
  Toast,
} from "@raycast/api";
import {
  inboxAck,
  inboxList,
  inboxSnooze,
  type AttentionItem,
  type InboxListResult,
} from "./lib/inboxDaemon";
import { queryDaemon } from "./socketClient";
import { toCodedFailure, type CodedActionFailure } from "./lib/actionErrors";
import { FailureState } from "./components/FailureState";
import { browserLabel, inboxReasonLabel } from "./view-model/commands";
/** The M127 map accessor: the inbox renders its shortcuts from the
 * generated map; `shortcutMap.test.ts` pins the context's A2 rule and
 * the ⌥A jump alignment. */
const inboxAction = (id: string) =>
  SHORTCUT_MAP.find(
    (entry) => entry.context === "raycastAgentInbox" && entry.id === id,
  )?.raycast;

/**
 * The Agent Inbox command (M105 T1; M116 T2, `docs/milestones/M116.md`):
 * the attention queue the daemon persists. The list is the daemon's
 * `inbox.list` snapshot in the shared order, the E action posts
 * `inbox.ack` (durable resolved state — handled items stay gone across
 * restarts, A1) and the S action posts `inbox.snooze` from the M113
 * presets (A1: snoozed items return on time). J/K move the selection;
 * the badge counts ride every `inbox.changed` push.
 */

async function showActionFailure(err: unknown): Promise<void> {
  const failure = toCodedFailure(err);
  await showToast({
    style: Toast.Style.Failure,
    title: `${failure.codeId} · ${failure.title}`,
    message: failure.remedy,
  });
}

function stateTag(item: AttentionItem): {
  value: string;
  color: "red" | "yellow" | "blue";
} {
  if (item.state === "snoozed") {
    return { value: "snoozed", color: "blue" };
  }
  return {
    value: inboxReasonLabel(
      item as unknown as Parameters<typeof inboxReasonLabel>[0],
    ),
    color: item.reason === "needs_attention" ? "red" : "yellow",
  };
}

export default function Command() {
  const [inbox, setInbox] = useState<InboxListResult | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [failure, setFailure] = useState<CodedActionFailure | null>(null);

  const refresh = async () => {
    try {
      setInbox(await inboxList());
      setFailure(null);
    } catch (err) {
      setFailure(toCodedFailure(err));
      await showActionFailure(err);
    } finally {
      setLoaded(true);
    }
  };

  useEffect(() => {
    void refresh();
  }, []);

  const ack = async (item: AttentionItem) => {
    try {
      const result = await inboxAck(item.id);
      await showToast({
        style: result.resolved ? Toast.Style.Success : Toast.Style.Failure,
        title: result.resolved
          ? i18n._({
              id: "inboxAckedToast",
              message: "Acknowledged — stays gone",
            })
          : i18n._({ id: "inboxAckGoneToast", message: "Already handled" }),
      });
      await refresh();
    } catch (err) {
      await showActionFailure(err);
    }
  };

  const snooze = async (item: AttentionItem) => {
    try {
      const result = await inboxSnooze(item.id, "ten_minutes");
      await showToast({
        style: Toast.Style.Success,
        title: i18n._({
          id: "inboxSnoozedToast",
          message: "Snoozed ten minutes — it returns on time",
        }),
        message: new Date(result.snoozed_until_ms).toLocaleTimeString(),
      });
      await refresh();
    } catch (err) {
      await showActionFailure(err);
    }
  };

  const counts = inbox?.counts ?? { new: 0, seen: 0, snoozed: 0 };

  return (
    <List
      isLoading={!loaded}
      searchBarPlaceholder={i18n._({
        id: "inboxSearchPlaceholder",
        message: "Filter the attention queue",
      })}
    >
      {failure ? (
        <FailureState
          failure={failure}
          handlers={{
            onRetry: () => void refresh(),
            onOpenCockpit: () =>
              void launchCommand({
                name: "index",
                type: LaunchType.UserInitiated,
              }),
          }}
        />
      ) : !loaded ? null : (
        <List.Section
          title={`${i18n._({ id: "inboxSectionTitle", message: "Waiting for you" })} · ${counts.new}/${counts.seen}/${counts.snoozed}`}
        >
          {(inbox?.items ?? []).length === 0 ? (
            <List.EmptyView
              title={i18n._({ id: "inboxEmpty", message: "Nothing needs you" })}
              description={i18n._({
                id: "inboxEmptyHint",
                message:
                  "Agent alerts arrive here — acknowledge or snooze them",
              })}
            />
          ) : (
            (inbox?.items ?? []).map((item) => (
              <List.Item
                key={item.id}
                title={item.title.length > 0 ? item.title : item.repo}
                subtitle={item.repo}
                accessoryTitle={browserLabel(item.browser)}
                accessories={[{ tag: stateTag(item) }]}
                icon={item.reason === "zip_ready" ? Icon.Box : Icon.Bell}
                actions={
                  <ActionPanel>
                    <Action
                      title={i18n._({
                        id: "inboxActionAck",
                        message: "Acknowledge",
                      })}
                      icon={Icon.Checkmark}
                      shortcut={inboxAction("acknowledge")}
                      onAction={() => ack(item)}
                    />
                    <Action
                      title={i18n._({
                        id: "inboxActionSnooze",
                        message: "Snooze 10m",
                      })}
                      icon={Icon.Moon}
                      shortcut={inboxAction("snooze")}
                      onAction={() => snooze(item)}
                    />
                    <Action
                      title={i18n._({
                        id: "inboxActionFocus",
                        message: "Jump next alert",
                      })}
                      icon={Icon.ArrowRight}
                      shortcut={inboxAction("jumpAlert")}
                      onAction={async () => {
                        // M129 round 3 (U-013): the action drives the real
                        // v1 jump seam — the same shim the cockpit and the
                        // menu bar ride — instead of presenting a hardcoded
                        // success toast for a no-op (INV-15).
                        try {
                          await queryDaemon({ type: "jump_next_alert" });
                          await showToast({
                            style: Toast.Style.Success,
                            title: i18n._({
                              id: "inboxJumpedToast",
                              message: "Jumped to the next agent alert",
                            }),
                          });
                        } catch (err) {
                          await showActionFailure(err);
                        }
                      }}
                    />
                  </ActionPanel>
                }
              />
            ))
          )}
        </List.Section>
      )}
    </List>
  );
}
