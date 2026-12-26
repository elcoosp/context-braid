import {
  Icon,
  Keyboard,
  LaunchType,
  MenuBarExtra,
  getPreferenceValues,
  launchCommand,
  open,
  openExtensionPreferences,
  showHUD,
} from "@raycast/api";
import { i18n, initI18n } from "./i18n";
import { MENU_BAR_GLYPHS } from "./designTokens.gen";
import { ProjectWorkspace, queryDaemon, TabContext } from "./socketClient";
import { copyTitles, copyWithFeedback } from "./lib/feedback";
import { useLiveDashboard } from "./lib/liveReact";
import {
  formatSubmenuTitle,
  formatTabTitle,
  getProjectIcon,
  getTabStatusIcon,
  isProjectActive,
  menuBarActionFailure,
  menuBarChrome,
  menuBarVisibility,
  nativeMenuBarNote,
  projectSectionTitle,
  zeroReposNote,
} from "./view-model/menuBar";

/**
 * The menu-bar command (M101 T1 — composition only; M107 T1 — a lightweight
 * view over the M102 live subscription). The pure view-models (title
 * truncation INV-05, registry-driven labels M35 T3, status icons, the M107
 * visibility/note decisions) live in `view-model/menuBar` and are
 * unit-tested there.
 */

initI18n();

interface MenuBarPrefs {
  notifyWhenFocused?: boolean;
  /** M107 T2: hide this item while the native menu bar is active. */
  hideWhenNativeMenuBarActive?: boolean;
}

export default function WorkspaceMenuBar() {
  const prefs = getPreferenceValues<MenuBarPrefs>();
  // M107 T1: the M102 live subscription (snapshot + delta pushes) is the
  // same stream the native menu bar renders, so the surfaces agree within
  // one refresh interval (A2). Raycast's own command interval (the
  // package.json `interval`) relaunches the command in the background; the
  // daemon-driven `open -g raycast://…` refresh no longer exists (T3).
  const { snapshot, controller } = useLiveDashboard({ clientVersion: "0.2.0" });

  // M125 T1/A2 (`docs/milestones/M125.md`): every menu-bar action failure
  // surfaces as a coded, actionable HUD line (M102 A2) — never swallowed,
  // never raw error text.
  const showActionHud = (err: unknown) => {
    const failure = menuBarActionFailure(err);
    void showHUD(`${failure.title} — ${failure.message}`);
  };

  if (menuBarVisibility(prefs) === "hidden") {
    // T2: the user keeps the native menu bar — the Raycast item renders
    // nothing while the interval relaunch keeps watching for the opt-out.
    return null;
  }

  const projects = snapshot.projects;
  const isOffline = snapshot.status === "down";
  const activeProjects = projects.filter(isProjectActive);
  const idleProjects = projects.filter((p) => !isProjectActive(p));
  const {
    title: menuTitle,
    icon: menuIcon,
    alertCount,
  } = menuBarChrome(projects, isOffline);

  const renderProjectSubmenu = (proj: ProjectWorkspace) => (
    <MenuBarExtra.Submenu
      key={proj.repo_path}
      title={formatSubmenuTitle(proj)}
      icon={getProjectIcon(proj)}
    >
      <MenuBarExtra.Section title={projectSectionTitle(proj)}>
        {proj.tabs.map((tab: TabContext) => (
          <MenuBarExtra.Item
            key={`${tab.browser}-${tab.tab_id}`}
            title={formatTabTitle(tab)}
            tooltip={tab.title || tab.url}
            icon={getTabStatusIcon(tab)}
            onAction={() =>
              controller
                .requestAction("tab.focus", {
                  browser: tab.browser,
                  window_id: tab.window_id,
                  tab_id: tab.tab_id,
                })
                .catch((err: unknown) => showActionHud(err))
            }
          />
        ))}
      </MenuBarExtra.Section>
      <MenuBarExtra.Section title={i18n._("Action")}>
        <MenuBarExtra.Item
          title={i18n._("Open in Editor")}
          icon={Icon.Code}
          onAction={() =>
            controller
              .requestAction("repo.open", {
                repo_path: proj.repo_path,
                target: "editor",
              })
              .catch((err: unknown) => showActionHud(err))
          }
        />
        <MenuBarExtra.Item
          title={i18n._("Open in Terminal")}
          icon={Icon.Terminal}
          onAction={() =>
            controller
              .requestAction("repo.open", {
                repo_path: proj.repo_path,
                target: "terminal",
              })
              .catch((err: unknown) => showActionHud(err))
          }
        />
        <MenuBarExtra.Item
          title={i18n._("Open in Finder")}
          icon={Icon.Finder}
          onAction={() =>
            open(proj.repo_path).catch((err: unknown) => showActionHud(err))
          }
        />
        {proj.repo_url && (
          <MenuBarExtra.Item
            title={i18n._("Open Repository on GitHub")}
            icon={Icon.Globe}
            onAction={() =>
              open(proj.repo_url!).catch((err: unknown) =>
                showActionHud(err),
              )
            }
          />
        )}
        {proj.has_alert && (
          <MenuBarExtra.Item
            title={i18n._("Mute Repo Alerts (30m)")}
            icon={Icon.BellDisabled}
            onAction={async () => {
              try {
                await controller.requestAction("repo.mute", {
                  repo_name: proj.repo_name,
                  duration_ms: 30 * 60 * 1000,
                });
                await showHUD(
                  i18n._({
                    id: "rRzI8x",
                    message: "Muted {0} for {muteMinutes}m",
                    values: { 0: proj.repo_name, muteMinutes: 30 },
                  }),
                );
              } catch (err) {
                showActionHud(err);
              }
            }}
          />
        )}
      </MenuBarExtra.Section>
    </MenuBarExtra.Submenu>
  );
  const note = nativeMenuBarNote();
  return (
    <MenuBarExtra
      icon={menuIcon}
      title={menuTitle}
      tooltip="ContextBraid"
      isLoading={snapshot.status === "connecting"}
    >
      {isOffline ? (
        <MenuBarExtra.Section title={i18n._("ContextBraid Engine Offline")}>
          <MenuBarExtra.Item
            title={i18n._("Open Project Cockpit")}
            icon={Icon.AppWindowSidebarLeft}
            onAction={() =>
              launchCommand({
                name: "index",
                type: LaunchType.UserInitiated,
              })
            }
          />
        </MenuBarExtra.Section>
      ) : (
        <>
          {alertCount > 0 && (
            <MenuBarExtra.Section>
              <MenuBarExtra.Item
                title={i18n._("Jump to Next Agent Alert")}
                icon={{
                  source: MENU_BAR_GLYPHS.needsAttention.icon,
                  tintColor: MENU_BAR_GLYPHS.needsAttention.tintColor,
                }}
                onAction={async () => {
                  // The v1 shim keeps serving jump until the daemon gains a
                  // v2 catalogue method for it (the cockpit rides the same
                  // shim — see `index.tsx`).
                  try {
                    await queryDaemon({ type: "jump_next_alert" });
                  } catch (err) {
                    showActionHud(err);
                  }
                }}
              />
            </MenuBarExtra.Section>
          )}
          {!isOffline && projects.length === 0 && (
            // M125 T1/A2: the live-but-empty popover explains itself —
            // no blank stretch between the header and Preferences.
            <MenuBarExtra.Section title={zeroReposNote().title}>
              <MenuBarExtra.Item
                title={i18n._({
                  id: "m125MenuBarCopyReposAdd",
                  message: "Copy `braid repos add` Command",
                })}
                tooltip={zeroReposNote().tooltip}
                icon={Icon.Terminal}
                onAction={() =>
                  void copyWithFeedback(
                    "braid repos add /path/to/repo",
                    copyTitles(),
                  )
                }
              />
            </MenuBarExtra.Section>
          )}
          {activeProjects.length > 0 && (
            <MenuBarExtra.Section title={i18n._("Active")}>
              {activeProjects.map(renderProjectSubmenu)}
            </MenuBarExtra.Section>
          )}
          {idleProjects.length > 0 && (
            <MenuBarExtra.Section title={i18n._("Repositories")}>
              {idleProjects.map(renderProjectSubmenu)}
            </MenuBarExtra.Section>
          )}
        </>
      )}
      <MenuBarExtra.Section title={i18n._("Preferences")}>
        <MenuBarExtra.Item
          title={
            prefs.notifyWhenFocused
              ? i18n._("Notifications: Always On")
              : i18n._("Notifications: Focus-Aware")
          }
          icon={prefs.notifyWhenFocused ? Icon.Bell : Icon.BellDisabled}
          onAction={() => openExtensionPreferences()}
        />
        <MenuBarExtra.Item
          title={i18n._("Open Project Cockpit")}
          icon={Icon.AppWindowSidebarLeft}
          shortcut={Keyboard.Shortcut.Common.Open}
          onAction={() =>
            launchCommand({
              name: "index",
              type: LaunchType.UserInitiated,
            })
          }
        />
        <MenuBarExtra.Item title={note.title} tooltip={note.tooltip} />
      </MenuBarExtra.Section>
    </MenuBarExtra>
  );
}
