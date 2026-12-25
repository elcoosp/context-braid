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
import type { ProjectWorkspace } from "@context-braid/client";
import { toCodedFailure, type CodedActionFailure } from "./lib/actionErrors";
import { searchSessions, type SessionSummary } from "./lib/sessionsSearch";
import { createWorkflowGateway } from "./lib/workflowGateway";
import { FailureState } from "./components/FailureState";
import { emptyStateCopy } from "./components/EmptyState";
import { sessionKindLabel, sessionMetaLine } from "./view-model/commands";

/**
 * The Search Sessions command (M105 T1, `docs/milestones/M105.md`): one
 * searchable surface over the M72 uniform `session.list` summaries — web,
 * CLI and editor agents alike. Titles only (INV-11/M72 T4: no conversation
 * content on the wire).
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
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [repoPaths, setRepoPaths] = useState<Map<string, string>>(new Map());
  const [query, setQuery] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [failure, setFailure] = useState<CodedActionFailure | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [sessionList, dashboard] = await Promise.all([
          gateway.listSessions(),
          gateway.getDashboard(),
        ]);
        if (cancelled) return;
        setSessions(sessionList);
        const paths = new Map<string, string>();
        for (const project of (dashboard.projects ??
          []) as ProjectWorkspace[]) {
          paths.set(project.repo_name, project.repo_path);
        }
        setRepoPaths(paths);
        setFailure(null);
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

  const matches = searchSessions(sessions, query, { limit: 20 });

  // M125 T1/A2 (`docs/milestones/M125.md`): failure, no-sessions-yet and
  // no-match are three distinct explained states — never one blank miss.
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
  } else if (matches.length === 0 && loaded && query.length === 0) {
    const copy = emptyStateCopy("no_sessions");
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
        id: "sessionsSearchPlaceholder",
        message: "Search sessions by title, agent or repo",
      })}
    >
      {emptyState ??
        (loaded && matches.length === 0 ? (
          <List.EmptyView
            title={i18n._({
              id: "sessionsNoMatch",
              message: "No matching sessions",
            })}
            description={i18n._({
              id: "sessionsNoMatchHint",
              message: "Sessions appear once agents report through the daemon",
            })}
          />
        ) : (
          matches.map((match) => {
            const repoPath = match.summary.repo
              ? repoPaths.get(match.summary.repo)
              : undefined;
            return (
              <List.Item
                key={match.summary.id}
                title={match.summary.title ?? match.summary.conversation_id}
                subtitle={match.summary.agent_id}
                accessoryTitle={sessionKindLabel(match.summary.kind)}
                accessories={[
                  {
                    tag: {
                      value: match.summary.status,
                      color:
                        match.summary.status === "live"
                          ? "green"
                          : match.summary.status === "blind"
                            ? "red"
                            : "gray",
                    },
                  },
                ]}
                icon={Icon.SpeechBubble}
                detail={
                  <List.Item.Detail
                    markdown={sessionMetaLine(match.summary, Date.now())}
                  />
                }
                actions={
                  <ActionPanel>
                    {repoPath ? (
                      <Action
                        title={i18n._({
                          id: "sessionsOpenRepo",
                          message: "Open Bound Repo in Editor",
                        })}
                        icon={Icon.Code}
                        onAction={async () => {
                          try {
                            await gateway.openRepo(repoPath, "editor");
                          } catch (err) {
                            await showActionFailure(err);
                          }
                        }}
                      />
                    ) : null}
                    <Action.CopyToClipboard
                      title={i18n._({
                        id: "sessionsCopyId",
                        message: "Copy Session Id",
                      })}
                      content={match.summary.id}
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
