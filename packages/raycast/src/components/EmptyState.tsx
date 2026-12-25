import {
  Action,
  ActionPanel,
  Color,
  Icon,
  List,
  type Image,
} from "@raycast/api";
import { i18n } from "../i18n";
import { SHORTCUT_MAP } from "../shortcutMap.gen";
import type { ClassifiedCockpitState } from "../view-model/emptyStates";
/** The M127 map accessor: the empty states' copy action renders its
 * shortcut from the generated map. */
const emptyAction = (id: string) =>
  SHORTCUT_MAP.find(
    (entry) => entry.context === "raycastCockpitEmpty" && entry.id === id,
  )?.raycast;

/**
 * The distinct empty states (M102 T3): daemon missing, daemon stopped, no
 * repos configured, no sessions, permissions missing (plus the honest
 * connecting/recovering states, INV-15) — each with a primary action. The
 * copy is resolved per state with literal `i18n._` calls so the Lingui
 * extractor sees every string (INV-07: 0 missing across the 7 locales).
 */
export interface EmptyStateHandlers {
  onInstall: () => void;
  onRetry: () => void;
  onPair: () => void;
  onCopyReposAdd: () => void;
  onCopyDoctor: () => void;
  pairFormTarget: React.ReactElement;
}

interface StateCopy {
  title: string;
  body: string;
  icon: Image.ImageLike;
}

/** Resolves the localized copy + icon for one empty state. */
export function emptyStateCopy(
  kind: ClassifiedCockpitState["kind"],
): StateCopy {
  switch (kind) {
    case "daemon_missing":
      return {
        title: i18n._({
          id: "0YEPcH",
          message: "ContextBraid local engine is not running",
        }),
        body: i18n._({
          id: "Xl2781",
          message:
            "Press Enter to automatically install and start the local background service.",
        }),
        icon: { source: Icon.Download, tintColor: Color.Blue },
      };
    case "daemon_stopped":
      return {
        title: i18n._({ id: "m102ConnLost", message: "Connection lost" }),
        body: i18n._({
          id: "m102ConnLostBody",
          message:
            "The local engine stopped responding — retry now or wait for the automatic reconnect.",
        }),
        icon: { source: Icon.Warning, tintColor: Color.Orange },
      };
    case "no_repos":
      return {
        title: i18n._({ id: "m102NoRepos", message: "No repositories yet" }),
        body: i18n._({
          id: "m102NoReposBody",
          message:
            "The engine discovered no repositories. Add one with `braid repos add /path/to/repo`.",
        }),
        icon: { source: Icon.Folder, tintColor: Color.SecondaryText },
      };
    case "no_sessions":
      return {
        title: i18n._({
          id: "m102NoSessions",
          message: "No AI agent sessions yet",
        }),
        body: i18n._({
          id: "m102NoSessionsBody",
          message:
            "Repositories are connected, but no AI agent tabs are linked yet.",
        }),
        icon: { source: Icon.Plug, tintColor: Color.SecondaryText },
      };
    case "permissions_missing":
      return {
        title: i18n._({ id: "m102Permissions", message: "Permission denied" }),
        body: i18n._({
          id: "m102PermissionsBody",
          message:
            "The engine refused this client's role or credentials. Run `braid doctor` to diagnose.",
        }),
        icon: { source: Icon.Lock, tintColor: Color.Red },
      };
    case "recovering":
      return {
        title: i18n._({ id: "m102Recovering", message: "Catching up…" }),
        body: i18n._({
          id: "m102RecoveringBody",
          message:
            "The subscription resynced after missed updates — the view is rebuilding.",
        }),
        icon: { source: Icon.Clock, tintColor: Color.Yellow },
      };
    case "connecting":
      return {
        title: i18n._({
          id: "m102Connecting",
          message: "Connecting to the local engine…",
        }),
        body: i18n._({
          id: "m102ConnectingBody",
          message:
            "Opening the private socket and negotiating the protocol handshake.",
        }),
        icon: { source: Icon.Clock, tintColor: Color.SecondaryText },
      };
    default:
      return {
        title: i18n._({ id: "m102LiveUnexpected", message: "Nothing to show" }),
        body: i18n._({
          id: "m102LiveUnexpectedBody",
          message:
            "The dashboard is live but has no matching sessions for this filter.",
        }),
        icon: { source: Icon.AppWindowGrid2x2, tintColor: Color.SecondaryText },
      };
  }
}

export function EmptyState({
  state,
  handlers,
}: {
  state: ClassifiedCockpitState;
  handlers: EmptyStateHandlers;
}) {
  const copy = emptyStateCopy(state.kind);
  return (
    <List.EmptyView
      icon={copy.icon}
      title={copy.title}
      description={copy.body}
      actions={
        <ActionPanel>
          {state.primaryAction === "install" && (
            <Action
              title={i18n._({ id: "Us7jY4", message: "Install and Start Now" })}
              icon={Icon.Download}
              onAction={handlers.onInstall}
            />
          )}
          {state.primaryAction === "retry" && (
            <Action
              title={i18n._({ id: "m102RetryNow", message: "Retry Now" })}
              icon={Icon.Clock}
              onAction={handlers.onRetry}
            />
          )}
          {state.primaryAction === "copy_repos_add" && (
            <Action
              title={i18n._({
                id: "m102CopyReposAdd",
                message: "Copy `braid repos add` Command",
              })}
              icon={Icon.Terminal}
              shortcut={emptyAction("copySetupCommand")}
              onAction={handlers.onCopyReposAdd}
            />
          )}
          {state.primaryAction === "pair_extension" && (
            <Action.Push
              title={i18n._({
                id: "faid0A",
                message: "Connect Browser Extension ID",
              })}
              icon={Icon.Plug}
              target={handlers.pairFormTarget}
            />
          )}
          {state.primaryAction === "run_doctor" && (
            <Action
              title={i18n._({
                id: "m102CopyDoctor",
                message: "Copy `braid doctor` Command",
              })}
              icon={Icon.WrenchScrewdriver}
              shortcut={emptyAction("copySetupCommand")}
              onAction={handlers.onCopyDoctor}
            />
          )}
          <Action.Push
            title={i18n._({ id: "wmVzS_", message: "Configure Extension ID" })}
            icon={Icon.Plug}
            target={handlers.pairFormTarget}
          />
        </ActionPanel>
      }
    />
  );
}
