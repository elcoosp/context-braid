import "./i18n";
import { i18n } from "./i18n";
import { useEffect, useMemo, useState } from "react";
import {
  Action,
  ActionPanel,
  Icon,
  List,
  LocalStorage,
  showToast,
  Toast,
} from "@raycast/api";
import type { ProjectWorkspace } from "@context-braid/client";
import { toCodedFailure } from "./lib/actionErrors";
import {
  acknowledge,
  InboxMemoryStore,
  pendingInbox,
  unacknowledge,
  type InboxAckStore,
  type InboxItem,
} from "./lib/agentInbox";
import { createWorkflowGateway } from "./lib/workflowGateway";
import { browserLabel, inboxReasonLabel } from "./view-model/commands";

/**
 * The Agent Inbox command (M105 T1, `docs/milestones/M105.md`): the
 * attention queue with ack/snooze. Ack is a local per-tab-state record
 * (INV-14); snooze is the daemon's own `repo.mute`, so the engine's
 * delivery policy stays the single source of truth.
 */

const SNOOZE_MS = 30 * 60_000;

/** The M105 ack store over Raycast `LocalStorage` (boolean adapter). */
const ackStore: InboxAckStore = {
  get: async (key) => (await LocalStorage.getItem<string>(key)) === "true",
  set: async (key, value) => {
    await LocalStorage.setItem(key, value ? "true" : "false");
  },
};

// The in-memory store remains the deterministic path for tests/examples;
// the command uses the LocalStorage adapter above.
void InboxMemoryStore;

async function showActionFailure(err: unknown): Promise<void> {
  const failure = toCodedFailure(err);
  await showToast({
    style: Toast.Style.Failure,
    title: `${failure.codeId} · ${failure.title}`,
    message: failure.remedy,
  });
}

export default function Command() {
  const gateway = useMemo(() => createWorkflowGateway(), []);
  const [, setProjects] = useState<ProjectWorkspace[]>([]);
  const [items, setItems] = useState<InboxItem[]>([]);
  const [loaded, setLoaded] = useState(false);

  const refresh = async () => {
    try {
      const dashboard = await gateway.getDashboard();
      const nextProjects = dashboard.projects ?? [];
      setProjects(nextProjects);
      setItems(await pendingInbox(nextProjects, ackStore, Date.now()));
    } catch (err) {
      await showActionFailure(err);
    } finally {
      setLoaded(true);
    }
  };

  useEffect(() => {
    void refresh();
  }, [gateway]);

  return (
    <List
      isLoading={!loaded}
      searchBarPlaceholder={i18n._({
        id: "inboxSearchPlaceholder",
        message: "Filter the attention queue",
      })}
    >
      <List.Section
        title={i18n._({ id: "inboxSectionTitle", message: "Waiting for you" })}
      >
        {items.length === 0 ? (
          <List.EmptyView
            title={i18n._({ id: "inboxEmpty", message: "Nothing needs you" })}
            description={i18n._({
              id: "inboxEmptyHint",
              message: "Agent alerts arrive here — acknowledge or snooze them",
            })}
          />
        ) : (
          items.map((item) => (
            <List.Item
              key={item.key}
              title={item.title.length > 0 ? item.title : item.repoName}
              subtitle={item.repoName}
              accessoryTitle={browserLabel(item.browser)}
              accessories={[
                {
                  tag: {
                    value: inboxReasonLabel(item),
                    color: item.reason === "needs_attention" ? "red" : "yellow",
                  },
                },
              ]}
              icon={item.reason === "zip_ready" ? Icon.Box : Icon.Bell}
              actions={
                <ActionPanel>
                  <Action
                    title={i18n._({
                      id: "inboxActionAck",
                      message: "Acknowledge",
                    })}
                    icon={Icon.Checkmark}
                    onAction={async () => {
                      await acknowledge(ackStore, item, Date.now());
                      await showToast({
                        style: Toast.Style.Success,
                        title: i18n._({
                          id: "inboxAckedToast",
                          message: "Acknowledged — same state stays quiet",
                        }),
                      });
                      await refresh();
                    }}
                  />
                  <Action
                    title={i18n._({
                      id: "inboxActionSnooze",
                      message: "Snooze Repo 30m (mute)",
                    })}
                    icon={Icon.Moon}
                    shortcut={{ modifiers: ["cmd"], key: "m" }}
                    onAction={async () => {
                      try {
                        await gateway.muteRepo(item.repoName, SNOOZE_MS);
                        await showToast({
                          style: Toast.Style.Success,
                          title: i18n._({
                            id: "inboxSnoozedToast",
                            message: "Repository snoozed for 30 minutes",
                          }),
                        });
                        await refresh();
                      } catch (err) {
                        await showActionFailure(err);
                      }
                    }}
                  />
                  <Action
                    title={i18n._({
                      id: "inboxActionUnack",
                      message: "Clear Acknowledgement",
                    })}
                    icon={Icon.RotateAntiClockwise}
                    onAction={async () => {
                      await unacknowledge(ackStore, item);
                      await refresh();
                    }}
                  />
                </ActionPanel>
              }
            />
          ))
        )}
      </List.Section>
    </List>
  );
}
