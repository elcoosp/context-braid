import {
  Action,
  ActionPanel,
  Color,
  Icon,
  List,
  type Image,
} from "@raycast/api";
import { i18n } from "../i18n";
import type { CodedActionFailure } from "../lib/actionErrors";
import { STATES_GUIDE_URL } from "../lib/docsLinks";

/**
 * The in-list fetch-failure state (M125 T1, `docs/milestones/M125.md`):
 * a failed list load renders the M102 coded failure — illustration, code
 * id + catalogue title, actionable remedy — with a primary Retry action,
 * the cockpit launcher and the states-catalogue docs link (A2: a fetch
 * failure never collapses into an honest-empty or blank view; INV-15).
 */
export interface FailureStateHandlers {
  onRetry: () => void;
  onOpenCockpit: () => void;
}

/** The failure illustration: the warning glyph, tinted like the denial states. */
export function failureStateIcon(): Image.ImageLike {
  return { source: Icon.Warning, tintColor: Color.Red };
}

export function FailureState({
  failure,
  handlers,
}: {
  failure: CodedActionFailure;
  handlers: FailureStateHandlers;
}) {
  return (
    <List.EmptyView
      icon={failureStateIcon()}
      title={`${failure.codeId} · ${failure.title}`}
      description={failure.remedy}
      actions={
        <ActionPanel>
          <Action
            title={i18n._({ id: "m102RetryNow", message: "Retry Now" })}
            icon={Icon.ArrowClockwise}
            onAction={handlers.onRetry}
          />
          <Action
            title={i18n._("Open Project Cockpit")}
            icon={Icon.AppWindowSidebarLeft}
            onAction={handlers.onOpenCockpit}
          />
          <Action.OpenInBrowser
            title={i18n._({
              id: "m125StatesGuide",
              message: "Open the States Catalogue",
            })}
            icon={Icon.Book}
            url={STATES_GUIDE_URL}
          />
        </ActionPanel>
      }
    />
  );
}
