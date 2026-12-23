import {
  ActionPanel,
  Clipboard,
  Icon,
  showToast,
  Toast,
  Action,
  Keyboard,
} from "@raycast/api";
import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";
import { i18n } from "../i18n";
import { buildAdapterReportPayload } from "../lib/adapterReport";
import type { SessionRowViewModel } from "../view-model/rows";

/**
 * The per-session actions (M101 T1: small cockpit components). Every daemon
 * action rides the injected {@link SessionActions} handlers so the panel
 * stays a pure shell; the M37 adapter-health report is built locally and
 * copied (INV-08, INV-11).
 */
export interface SessionActions {
  /** `tab.focus` through the cockpit's action pipeline. */
  focusTab(
    proj: ProjectWorkspace,
    tab: TabContextPayload,
    roleName: string,
  ): void;
  /** Wraps a daemon round-trip with success/failure feedback. */
  runDaemonAction(label: string, run: () => Promise<void>): void;
  /** `cycle_project` legacy shim call. */
  cycleProject(proj: ProjectWorkspace): Promise<void>;
  /** `jump_next_alert` legacy shim call. */
  jumpNextAlert(): Promise<void>;
  /** `repo.open` (editor target) call. */
  openInEditor(proj: ProjectWorkspace): Promise<void>;
  /** `repo.open` (terminal target) call. */
  openTerminal(proj: ProjectWorkspace): Promise<void>;
  /** Optimistic mute toggle with rollback (M102). */
  toggleMute(proj: ProjectWorkspace): void;
  /** The ⌘U drop-prompt flow (confirm, concealed copy, auto-clear). */
  copyDropPrompt(proj: ProjectWorkspace): Promise<void>;
  toggleDetail(): void;
  /** Lazily-rendered pairing form target (kept in index to avoid navigation imports). */
  pairFormTarget: React.ReactElement;
  /** Current preferences-derived values used by the labels. */
  muteMinutes: number;
  showDetail: boolean;
}

export function ActionsPanel({
  proj,
  tab,
  row,
  actions,
}: {
  proj: ProjectWorkspace;
  tab: TabContextPayload;
  row: SessionRowViewModel;
  actions: SessionActions;
}) {
  const muted = (proj.muted_until_ms ?? 0) > Date.now();

  return (
    <ActionPanel>
      {tab.adapter_health && tab.adapter_health.state !== "ok" && (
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
      )}
      <ActionPanel.Section
        title={i18n._({
          id: "UxKoFf",
          message: "Navigation",
        })}
      >
        <Action
          title={i18n._({
            id: "CSREUX",
            message: "Switch to {0} ({1})",
            values: {
              0: proj.repo_name,
              1: row.role.name,
            },
          })}
          icon={Icon.ArrowRight}
          onAction={() => actions.focusTab(proj, tab, row.role.name)}
        />
        <Action
          title={i18n._({
            id: "T51bMr",
            message: "Cycle Project Windows",
          })}
          icon={Icon.Switch}
          shortcut={{ modifiers: ["opt"], key: "tab" }}
          onAction={() => {
            void actions.runDaemonAction(proj.repo_name, async () => {
              await actions.cycleProject(proj);
            });
          }}
        />
        <Action
          title={i18n._({
            id: "nHdPm9",
            message: "Jump to Next Agent Alert",
          })}
          icon={Icon.Bolt}
          shortcut={{ modifiers: ["opt"], key: "a" }}
          onAction={() => {
            void actions.runDaemonAction(proj.repo_name, async () => {
              await actions.jumpNextAlert();
            });
          }}
        />
      </ActionPanel.Section>

      <ActionPanel.Section
        title={i18n._({
          id: "UsyU-l",
          message: "Git & GitHub",
        })}
      >
        {row.latestPr && row.latestPr.url && (
          <Action.OpenInBrowser
            title={i18n._({
              id: "MB7Bqw",
              message: "Open Latest PR (#{0})",
              values: {
                0: row.latestPr.number,
              },
            })}
            url={row.latestPr.url}
            icon={Icon.Globe}
            shortcut={{ modifiers: ["cmd"], key: "g" }}
          />
        )}
        {proj.repo_url && (
          <Action.OpenInBrowser
            title={i18n._({
              id: "b2C2hd",
              message: "Open Repository on GitHub",
            })}
            url={proj.repo_url}
            icon={Icon.Link}
            shortcut={{
              modifiers: ["cmd", "shift"],
              key: "g",
            }}
          />
        )}
        {proj.last_commit_sha && (
          <Action.CopyToClipboard
            title={i18n._({
              id: "_EYfiL",
              message: "Copy HEAD Commit SHA ({0})",
              values: {
                0: proj.last_commit_sha,
              },
            })}
            content={proj.last_commit_sha}
            shortcut={{
              modifiers: ["cmd", "shift"],
              key: "h",
            }}
          />
        )}
      </ActionPanel.Section>

      <ActionPanel.Section
        title={i18n._({
          id: "pmUArF",
          message: "Workspace",
        })}
      >
        <Action
          title={i18n._({
            id: "Z5IrB3",
            message: "Open in {0}",
            values: {
              0: row.editorLabel,
            },
          })}
          icon={row.editorIcon}
          shortcut={Keyboard.Shortcut.Common.Edit}
          onAction={() => {
            void actions.runDaemonAction(proj.repo_name, async () => {
              await actions.openInEditor(proj);
              await showToast({
                style: Toast.Style.Success,
                title: i18n._({
                  id: "uc2X47",
                  message: "Opened in {0}",
                  values: {
                    0: row.editorLabel,
                  },
                }),
              });
            });
          }}
        />
        <Action
          title={
            muted
              ? i18n._({
                  id: "3lMESr",
                  message: "Unmute Repo Alerts",
                })
              : i18n._({
                  id: "6fzWH-",
                  message: "Mute Repo Alerts ({muteMinutes}m)",
                  values: {
                    muteMinutes: actions.muteMinutes,
                  },
                })
          }
          icon={muted ? Icon.Bell : Icon.BellDisabled}
          shortcut={{ modifiers: ["cmd"], key: "m" }}
          onAction={() => actions.toggleMute(proj)}
        />
        <Action
          title={i18n._({
            id: "BJpGCq",
            message: "Open in Terminal",
          })}
          icon={Icon.Terminal}
          shortcut={{ modifiers: ["cmd"], key: "t" }}
          onAction={() => {
            void actions.runDaemonAction(proj.repo_name, async () => {
              await actions.openTerminal(proj);
              await showToast({
                style: Toast.Style.Success,
                title: `Terminal • ${proj.repo_name}`,
              });
            });
          }}
        />
        <Action
          title={
            actions.showDetail
              ? i18n._({
                  id: "IJOMB_",
                  message: "Hide Detail Pane",
                })
              : i18n._({
                  id: "DcYffY",
                  message: "Show Detail Pane",
                })
          }
          icon={Icon.Sidebar}
          shortcut={{ modifiers: ["cmd"], key: "i" }}
          onAction={() => actions.toggleDetail()}
        />
        <Action
          title={i18n._({
            id: "dropZipPromptCmd",
            message: "Copy Agent ZIP Drop Prompt",
          })}
          icon={Icon.Upload}
          shortcut={{ modifiers: ["cmd"], key: "u" }}
          onAction={() => {
            void actions.runDaemonAction(proj.repo_name, () =>
              actions.copyDropPrompt(proj),
            );
          }}
        />
        <Action.CopyToClipboard
          title={i18n._({
            id: "EP87tx",
            message: "Copy Repository Path",
          })}
          content={proj.repo_path}
          shortcut={Keyboard.Shortcut.Common.Copy}
        />
        <Action.ShowInFinder path={proj.repo_path} />
        <Action.Push
          title={i18n._({
            id: "faid0A",
            message: "Connect Browser Extension ID",
          })}
          icon={Icon.Plug}
          target={actions.pairFormTarget}
        />
      </ActionPanel.Section>
    </ActionPanel>
  );
}
