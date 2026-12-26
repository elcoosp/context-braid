import { i18n } from "./i18n";
import { SHORTCUT_MAP } from "./shortcutMap.gen";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  getPreferenceValues,
  openExtensionPreferences,
  showToast,
  Toast,
  Icon,
  List,
  Action,
  ActionPanel,
} from "@raycast/api";
import { ensureBraidInstalledAndRunning } from "./bootstrap";
import { detectBraidInstall, installGuidance } from "./lib/appInstall";
import { PairBrowserForm } from "./PairBrowserForm";
import { ProjectWorkspace, queryDaemon, TabContext } from "./socketClient";
import { runDaemonAction, toggleRepoMute } from "./lib/daemonActions";
import { showActionFailure } from "./lib/actionErrors";
import { confirmThenCopyDropPrompt } from "./lib/dropFlow";
import {
  copyTitles,
  copyWithFeedback,
  syncDaemonPreferences,
  type DaemonPreferences,
} from "./lib/feedback";
import { useLiveDashboard } from "./lib/liveReact";
import { useRepoSessions } from "./lib/repoSessionsReact";
import {
  filterProjects,
  FILTER_OPTIONS,
  type StatusFilter,
} from "./view-model/rows";
import { repoTimelineForSnapshot } from "./view-model/turnTimeline";
import { classifyCockpitState } from "./view-model/emptyStates";
import { RepoSection } from "./components/RepoSection";
import { EmptyState } from "./components/EmptyState";
import type { SessionActions } from "./components/ActionsPanel";
/** The M127 map accessor: shortcuts render from the generated map (`design/shortcuts.json`). */
const cockpitAction = (id: string) =>
  SHORTCUT_MAP.find(
    (entry) => entry.context === "raycastCockpit" && entry.id === id,
  )?.raycast;

/**
 * The cockpit command (M101 T1 composition + M102 T1/T2/T3): the live
 * dashboard subscription replaces the 1.5 s poll (A1: no periodic daemon
 * work), mute rides the optimistic overlay with coded error toasts (A2)
 * and the empty states are distinct and actionable (T3). The M72 session
 * summaries ride the same live connection (`useRepoSessions`, M104 T1),
 * so each repo's turn timeline reaches the detail pane over the fetch the
 * dashboard's own events trigger — no separate socket, no poll.
 */

type BraidPreferences = {
  notifyWhenFocused?: boolean;
  autoDownloadZip?: boolean;
  favoriteEditor?: string;
  muteDurationMinutes?: string;
};

/** The honest setup-command copy (M129 round 3, U-015): shared by the
 * empty-state handlers — a rejected clipboard write names itself on the
 * failure toast instead of vanishing. */
const copySetupCommand = (command: string) =>
  void copyWithFeedback(command, copyTitles());

export default function Command() {
  const prefs = getPreferenceValues<BraidPreferences>();
  const muteMinutes = Math.max(
    1,
    Number.parseInt(prefs.muteDurationMinutes ?? "30", 10) || 30,
  );
  const syncedPrefsKey = useRef<string>("");
  const [filter, setFilter] = useState<StatusFilter>("all");
  const [showDetail, setShowDetail] = useState<boolean>(true);
  const { snapshot, controller } = useLiveDashboard({ clientVersion: "0.2.0" });
  // M104 T1: the M72 `session.list` summaries ride the live connection;
  // `sync` fetches once per repo-set change (debounced, min-interval
  // throttled) and `unavailable` degrades honestly (INV-15).
  const sessions = useRepoSessions((method, params) =>
    controller.requestAction(method, params),
  );

  const installEngine = async () => {
    // M106 T1: detect first, guide second, download never automatically —
    // the checksum-verified binary fetch remains the explicit fallback
    // inside `ensureBraidInstalledAndRunning`.
    const detection = detectBraidInstall();
    const guidance = installGuidance(detection);
    const toast = await showToast({
      style: Toast.Style.Animated,
      title: i18n._({
        id: "13MsVT",
        message: "Starting ContextBraid engine...",
      }),
      message: guidance.headline,
    });
    try {
      await ensureBraidInstalledAndRunning();
      toast.style = Toast.Style.Success;
      toast.title = i18n._({
        id: "nRAiAG",
        message: "ContextBraid engine active",
      });
      await controller.retryNow();
    } catch (err) {
      toast.style = Toast.Style.Failure;
      toast.title = i18n._({ id: "3VczXj", message: "Installation error" });
      toast.message = err instanceof Error ? err.message : String(err);
    }
  };

  const toggleRepoMuteFor = (proj: ProjectWorkspace) =>
    toggleRepoMute(controller, proj, muteMinutes);

  const actions = useMemo<SessionActions>(() => {
    const focusTab = (
      proj: ProjectWorkspace,
      tab: TabContext,
      roleName: string,
    ) => {
      controller
        .requestAction("tab.focus", {
          browser: tab.browser,
          window_id: tab.window_id,
          tab_id: tab.tab_id,
        })
        .then(() =>
          showToast({
            style: Toast.Style.Success,
            title: `${proj.repo_name} • ${roleName}`,
          }),
        )
        .catch((err: unknown) => void showActionFailure(err));
    };
    return {
      focusTab,
      runDaemonAction,
      // The v1 shim keeps serving cycle/jump until the daemon gains v2
      // catalogue methods for them.
      cycleProject: (proj) =>
        queryDaemon({ type: "cycle_project", repo_name: proj.repo_name }).then(
          () => undefined,
        ),
      jumpNextAlert: () =>
        queryDaemon({ type: "jump_next_alert" }).then(() => undefined),
      openInEditor: (proj) =>
        controller
          .requestAction("repo.open", {
            repo_path: proj.repo_path,
            target: "editor",
          })
          .then(() => undefined),
      openTerminal: (proj) =>
        controller
          .requestAction("repo.open", {
            repo_path: proj.repo_path,
            target: "terminal",
          })
          .then(() => undefined),
      toggleMute: toggleRepoMuteFor,
      copyDropPrompt: (proj) => confirmThenCopyDropPrompt(proj.repo_name),
      toggleDetail: () => setShowDetail((prev) => !prev),
      pairFormTarget: (
        <PairBrowserForm onDone={() => void controller.retryNow()} />
      ),
      muteMinutes,
      showDetail,
    };
  }, [muteMinutes, showDetail, controller]);

  useEffect(() => {
    sessions.sync(snapshot.projects);
  }, [snapshot.projects, sessions]);

  useEffect(() => {
    const params: DaemonPreferences = {
      auto_download_zip:
        typeof prefs.autoDownloadZip === "boolean"
          ? prefs.autoDownloadZip
          : false,
      favorite_editor: prefs.favoriteEditor || "zed",
      notify_when_focused:
        typeof prefs.notifyWhenFocused === "boolean"
          ? prefs.notifyWhenFocused
          : false,
    };
    const key = JSON.stringify(params);
    if (key !== syncedPrefsKey.current) {
      syncedPrefsKey.current = key;
      // M129 round 3 (U-016): a rejected `config.set` means the daemon
      // never learned the setting the preferences UI presents as chosen —
      // the coded failure names itself instead of being swallowed.
      void syncDaemonPreferences(controller, params);
    }
  }, [
    prefs.autoDownloadZip,
    prefs.favoriteEditor,
    prefs.notifyWhenFocused,
    controller,
  ]);

  const filteredProjects = filterProjects(snapshot.projects, filter);
  const classified = classifyCockpitState({
    status: snapshot.status,
    projects: snapshot.projects,
    wasLive: snapshot.wasLive,
    error: snapshot.error,
  });
  // A live dashboard whose filter hides every row gets its own honest view.
  const emptyState =
    classified.kind === "live" && filteredProjects.length === 0
      ? { kind: "live" as const, primaryAction: "none" as const, error: null }
      : classified;
  const emptyHandlers = {
    onInstall: installEngine,
    onRetry: () => void controller.retryNow(),
    onPair: () => undefined,
    // M129 round 3 (U-015): a rejected setup copy names itself (the U-001 class).
    onCopyReposAdd: () => copySetupCommand("braid repos add /path/to/repo"),
    onCopyDoctor: () => copySetupCommand("braid doctor"),
    pairFormTarget: (
      <PairBrowserForm onDone={() => void controller.retryNow()} />
    ),
  };

  return (
    <List
      isLoading={snapshot.status === "connecting"}
      isShowingDetail={showDetail}
      searchBarPlaceholder={i18n._({
        id: "KVBM8V",
        message: "Search a repo, branch, AI agent, or editor...",
      })}
      searchBarAccessory={
        <List.Dropdown
          tooltip={i18n._({ id: "KwybLi", message: "Filter by status" })}
          value={filter}
          onChange={(v) => setFilter(v as StatusFilter)}
        >
          {FILTER_OPTIONS.map((option) => (
            <List.Dropdown.Item
              key={option.value}
              title={i18n._({ id: option.id, message: option.message })}
              value={option.value}
              icon={option.icon}
            />
          ))}
        </List.Dropdown>
      }
      actions={
        <ActionPanel>
          <Action
            title={i18n._({ id: "cyuks0", message: "Install / Start Engine" })}
            icon={Icon.Download}
            onAction={installEngine}
          />
          <Action
            title={i18n._({
              id: "4UQiFn",
              message: "Open Extension Preferences",
            })}
            icon={Icon.Gear}
            shortcut={cockpitAction("openPreferences")}
            onAction={openExtensionPreferences}
          />
          <Action.Push
            title={i18n._({
              id: "faid0A",
              message: "Connect Browser Extension ID",
            })}
            icon={Icon.Plug}
            target={
              <PairBrowserForm onDone={() => void controller.retryNow()} />
            }
          />
        </ActionPanel>
      }
    >
      {emptyState.kind !== "live" && (
        <EmptyState state={emptyState} handlers={emptyHandlers} />
      )}
      {emptyState.kind === "live" &&
        filteredProjects.map((proj) => (
          <RepoSection
            key={proj.repo_name}
            proj={proj}
            actions={actions}
            showDetail={showDetail}
            timelineMarkdown={repoTimelineForSnapshot(
              sessions.snapshot,
              proj.repo_name,
            )}
          />
        ))}
    </List>
  );
}
