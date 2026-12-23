import "./i18n";
import { i18n } from "./i18n";
import { useEffect, useMemo, useState } from "react";
import {
  Action,
  ActionPanel,
  Icon,
  List,
  showToast,
  Toast,
} from "@raycast/api";
import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";
import { toCodedFailure } from "./lib/actionErrors";
import { buildPinCorrection, pinCandidates } from "./lib/pinTab";
import { createWorkflowGateway } from "./lib/workflowGateway";
import { browserLabel, pinCandidateSubtitle } from "./view-model/commands";

/**
 * The Pin Tab command (M105 T1, `docs/milestones/M105.md`): pin an agent
 * tab to a repository with the matching explanation, persisting the
 * correction through the M70 `learning.correct` seam (A2).
 */

async function showActionFailure(err: unknown): Promise<void> {
  const failure = toCodedFailure(err);
  await showToast({
    style: Toast.Style.Failure,
    title: `${failure.codeId} · ${failure.title}`,
    message: failure.remedy,
  });
}

async function showPinned(repoName: string): Promise<void> {
  await showToast({
    style: Toast.Style.Success,
    title: i18n._({
      id: "pinTabPinnedToast",
      message: "Pinned — the matcher learns (M70)",
    }),
    message: repoName,
  });
}

function conversationIdFor(tab: TabContextPayload): string {
  // The M39 identity: the conversation id when the reporter published one
  // (the tab URL fallback is what the cockpit has on the wire).
  return tab.url;
}

type WorkflowGateway = ReturnType<typeof createWorkflowGateway>;

/** The candidate list the tab action pushes to (T1: the explanation UI). */
function PinCandidates(props: {
  tab: TabContextPayload;
  projects: ProjectWorkspace[];
  gateway: WorkflowGateway;
}) {
  const { tab, projects, gateway } = props;
  const candidates = pinCandidates(tab, projects);
  return (
    <List
      searchBarPlaceholder={i18n._({
        id: "pinTabCandidatesPlaceholder",
        message: "Filter candidate repos",
      })}
    >
      <List.Section
        title={i18n._({
          id: "pinTabCandidatesTitle",
          message: "Pin to repository",
        })}
      >
        {candidates.slice(0, 10).map((candidate) => (
          <List.Item
            key={candidate.repoName}
            title={candidate.repoName}
            subtitle={pinCandidateSubtitle(candidate)}
            icon={Icon.Link}
            actions={
              <ActionPanel>
                <Action
                  title={i18n._({
                    id: "pinTabPinAction",
                    message: "Pin To This Repo",
                  })}
                  icon={Icon.Link}
                  onAction={async () => {
                    try {
                      await gateway.pinConversation(
                        buildPinCorrection(
                          tab.browser,
                          conversationIdFor(tab),
                          candidate.repoName,
                        ),
                      );
                      await showPinned(candidate.repoName);
                    } catch (err) {
                      await showActionFailure(err);
                    }
                  }}
                />
              </ActionPanel>
            }
          />
        ))}
      </List.Section>
    </List>
  );
}

export default function Command() {
  const gateway = useMemo(() => createWorkflowGateway(), []);
  const [projects, setProjects] = useState<ProjectWorkspace[]>([]);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const dashboard = await gateway.getDashboard();
        if (!cancelled) setProjects(dashboard.projects ?? []);
      } catch (err) {
        await showActionFailure(err);
      } finally {
        if (!cancelled) setLoaded(true);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [gateway]);

  // Recent tabs across projects, newest first — the pin targets.
  const tabs: Array<{ tab: TabContextPayload; repoName: string }> = projects
    .flatMap((project) =>
      (project.tabs ?? []).map((tab) => ({ tab, repoName: project.repo_name })),
    )
    .sort((a, b) => b.tab.updated_at_ms - a.tab.updated_at_ms)
    .slice(0, 30);

  return (
    <List
      isLoading={!loaded}
      searchBarPlaceholder={i18n._({
        id: "pinTabSearchPlaceholder",
        message: "Filter agent tabs",
      })}
    >
      {tabs.map(({ tab, repoName }) => {
        const candidates = pinCandidates(tab, projects);
        const best = candidates[0];
        return (
          <List.Item
            key={`${tab.browser}:${tab.window_id}:${tab.tab_id}`}
            title={tab.title.length > 0 ? tab.title : tab.url}
            subtitle={browserLabel(tab.browser)}
            accessoryTitle={repoName}
            accessories={
              best && best.matchedOn.length > 0
                ? [{ tag: { value: `↔ ${best.repoName}`, color: "blue" } }]
                : []
            }
            icon={Icon.Link}
            actions={
              <ActionPanel>
                <Action.Push
                  title={i18n._({ id: "pinTabPinTo", message: "Pin To Repo…" })}
                  icon={Icon.Link}
                  target={
                    <PinCandidates
                      tab={tab}
                      projects={projects}
                      gateway={gateway}
                    />
                  }
                />
                <Action
                  title={i18n._({
                    id: "pinTabCopyLink",
                    message: "Copy Conversation Link",
                  })}
                  icon={Icon.Clipboard}
                  onAction={async () => {
                    const { Clipboard } = await import("@raycast/api");
                    await Clipboard.copy(tab.url);
                  }}
                />
              </ActionPanel>
            }
          />
        );
      })}
    </List>
  );
}
