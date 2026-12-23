import {
  Color,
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
import { useCachedPromise } from "@raycast/utils";
import { i18n, initI18n } from "./i18n";
import { ProjectWorkspace, queryDaemon, TabContext } from "./socketClient";
import {
  formatSubmenuTitle,
  formatTabTitle,
  getProjectIcon,
  getTabStatusIcon,
  isProjectActive,
  menuBarChrome,
  projectSectionTitle,
} from "./view-model/menuBar";

/**
 * The menu-bar command (M101 T1 — composition only). The pure view-models
 * (title truncation INV-05, registry-driven labels M35 T3, status icons)
 * live in `view-model/menuBar` and are unit-tested there.
 */

initI18n();

interface MenuBarPrefs {
  notifyWhenFocused?: boolean;
}

async function fetchDashboardState(): Promise<{
  projects: ProjectWorkspace[];
  isOffline: boolean;
}> {
  try {
    const res = await queryDaemon<{ projects?: ProjectWorkspace[] }>({
      type: "get_dashboard",
    });
    if (Array.isArray(res?.projects)) {
      return { projects: res.projects, isOffline: false };
    }
    return { projects: [], isOffline: true };
  } catch {
    return { projects: [], isOffline: true };
  }
}

export default function WorkspaceMenuBar() {
  const prefs = getPreferenceValues<MenuBarPrefs>();
  const { data, isLoading, revalidate } = useCachedPromise(
    fetchDashboardState,
    [],
    {
      keepPreviousData: true,
    },
  );

  const projects = data?.projects ?? [];
  const isOffline = data?.isOffline ?? false;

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
            onAction={async () => {
              await queryDaemon({
                type: "focus_target",
                browser: tab.browser,
                window_id: tab.window_id,
                tab_id: tab.tab_id,
              });
              void revalidate();
            }}
          />
        ))}
      </MenuBarExtra.Section>
      <MenuBarExtra.Section title={i18n._("Action")}>
        <MenuBarExtra.Item
          title={i18n._("Open in Editor")}
          icon={Icon.Code}
          onAction={() =>
            queryDaemon({ type: "open_editor", repo_path: proj.repo_path })
          }
        />
        <MenuBarExtra.Item
          title={i18n._("Open in Terminal")}
          icon={Icon.Terminal}
          onAction={() =>
            queryDaemon({ type: "open_terminal", repo_path: proj.repo_path })
          }
        />
        <MenuBarExtra.Item
          title={i18n._("Open in Finder")}
          icon={Icon.Finder}
          onAction={() => open(proj.repo_path)}
        />
        {proj.repo_url && (
          <MenuBarExtra.Item
            title={i18n._("Open Repository on GitHub")}
            icon={Icon.Globe}
            onAction={() => open(proj.repo_url!)}
          />
        )}
        {proj.has_alert && (
          <MenuBarExtra.Item
            title={i18n._("Mute Repo Alerts (30m)")}
            icon={Icon.BellDisabled}
            onAction={async () => {
              await queryDaemon({
                type: "toggle_repo_mute",
                repo_name: proj.repo_name,
                duration_ms: 30 * 60 * 1000,
              });
              void revalidate();
              await showHUD(`Muted ${proj.repo_name} for 30m`);
            }}
          />
        )}
      </MenuBarExtra.Section>
    </MenuBarExtra.Submenu>
  );
  return (
    <MenuBarExtra
      icon={menuIcon}
      title={menuTitle}
      tooltip="ContextBraid"
      isLoading={isLoading && !data}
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
                icon={{ source: Icon.ExclamationMark, tintColor: Color.Red }}
                onAction={async () => {
                  await queryDaemon({ type: "jump_next_alert" });
                  void revalidate();
                }}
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
          </MenuBarExtra.Section>
        </>
      )}
    </MenuBarExtra>
  );
}
