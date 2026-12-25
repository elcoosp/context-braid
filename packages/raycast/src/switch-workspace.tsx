import "./i18n";
import { i18n } from "./i18n";
import { useEffect, useMemo, useState } from "react";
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
import { toCodedFailure, type CodedActionFailure } from "./lib/actionErrors";
import { rankWorkspaces } from "./lib/workspaceSwitcher";
import { createWorkflowGateway } from "./lib/workflowGateway";
import { FailureState } from "./components/FailureState";
import { emptyStateCopy } from "./components/EmptyState";
import type { ProjectWorkspace } from "@context-braid/client";

/**
 * The fuzzy Switch Workspace command (M105 T1, `docs/milestones/M105.md`):
 * search the dashboard's workspaces and jump — open the repo in the editor
 * or focus the agent tab. Every action failure is a coded, localized toast
 * (M102 A2 path).
 */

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
  const [projects, setProjects] = useState<ProjectWorkspace[]>([]);
  const [query, setQuery] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [failure, setFailure] = useState<CodedActionFailure | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const dashboard = await gateway.getDashboard();
        if (!cancelled) {
          setProjects(dashboard.projects ?? []);
          setFailure(null);
        }
      } catch (err) {
        if (!cancelled) setFailure(toCodedFailure(err));
        await showActionFailure(err);
      } finally {
        if (!cancelled) setLoaded(true);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [gateway, reloadKey]);

  const matches = rankWorkspaces(query, projects, { limit: 10 });

  // M125 T1/A2 (`docs/milestones/M125.md`): failure, first run and
  // no-match stay three distinct explained states.
  let emptyState: React.ReactElement | null = null;
  if (failure) {
    emptyState = (
      <FailureState
        failure={failure}
        handlers={{
          onRetry: () => setReloadKey((key) => key + 1),
          onOpenCockpit: () =>
            void launchCommand({
              name: "index",
              type: LaunchType.UserInitiated,
            }),
        }}
      />
    );
  } else if (loaded && projects.length === 0) {
    const copy = emptyStateCopy("no_repos");
    emptyState = (
      <List.EmptyView
        icon={copy.icon}
        title={copy.title}
        description={copy.body}
      />
    );
  }

  return (
    <List
      isLoading={!loaded}
      searchText={query}
      onSearchTextChange={setQuery}
      searchBarPlaceholder={i18n._({
        id: "switcherSearchPlaceholder",
        message: "Search workspaces by repo, branch or agent task",
      })}
    >
      {emptyState ??
        (loaded && matches.length === 0 ? (
          <List.EmptyView
            title={i18n._({
              id: "switcherNoMatch",
              message: "No matching workspace",
            })}
            description={i18n._({
              id: "switcherNoMatchHint",
              message:
                "The cockpit shows every braided repo and its agent tabs",
            })}
          />
        ) : (
          matches.map((match) => {
            const firstTab = match.project.tabs?.[0];
            return (
              <List.Item
                key={match.project.repo_name}
                title={match.project.repo_name}
                subtitle={match.project.git_branch}
                accessoryTitle={match.matchedOn.join("+")}
                icon={Icon.AppWindow}
                actions={
                  <ActionPanel>
                    {firstTab ? (
                      <Action
                        title={i18n._({
                          id: "switcherFocusAgent",
                          message: "Focus Agent Tab",
                        })}
                        icon={Icon.ArrowRight}
                        onAction={async () => {
                          try {
                            await gateway.focusTab(
                              firstTab.browser,
                              firstTab.window_id,
                              firstTab.tab_id,
                            );
                          } catch (err) {
                            await showActionFailure(err);
                          }
                        }}
                      />
                    ) : null}
                    <Action
                      title={i18n._({
                        id: "switcherOpenEditor",
                        message: "Open in Editor",
                      })}
                      icon={Icon.Code}
                      onAction={async () => {
                        try {
                          await gateway.openRepo(
                            match.project.repo_path,
                            "editor",
                          );
                        } catch (err) {
                          await showActionFailure(err);
                        }
                      }}
                    />
                    <Action
                      title={i18n._({
                        id: "switcherOpenTerminal",
                        message: "Open in Terminal",
                      })}
                      icon={Icon.Terminal}
                      onAction={async () => {
                        try {
                          await gateway.openRepo(
                            match.project.repo_path,
                            "terminal",
                          );
                        } catch (err) {
                          await showActionFailure(err);
                        }
                      }}
                    />
                  </ActionPanel>
                }
              />
            );
          })
        ))}
    </List>
  );
}
