/**
 * M200 T1/A2 — the `focus-repo` Raycast AI tool
 * (`docs/milestones/M200.md` A2: "State-changing tools always confirm").
 *
 * Focus drives the user's windows — a state change — so the module
 * declares the real `Tool.Confirmation` export: Raycast runs it *before*
 * the tool with the same input, and the descriptors name exactly what
 * will be focused (repository, resolved target) before anything moves.
 * The resolution is the same one-shot dashboard read the M99
 * `braid://focus` route takes: needs-attention tab first, then the
 * focused tab, then the first bound tab, else the favorite editor.
 * The confirmation stays metadata-only (no tab titles, no URLs).
 */
import type { Tool } from "@raycast/api";

import { i18n } from "../i18n";
import {
  createAiGateway,
  withDefaultContext,
  type AiToolContext,
} from "../lib/aiTools";

/** The tool input: the repository to focus (as the picker offers it). */
interface Input {
  /** The repository name (the daemon's discovery name, not a path). */
  repo: string;
}

/** Where the focus would land — the confirmation's metadata. */
interface FocusPreview {
  target: "agent-tab" | "editor";
  /** The browser holding the tab (absent for the editor fallback). */
  browser?: string;
}

/** Resolves the focus target without acting (the confirmation's read). */
async function previewFocus(input: Input): Promise<FocusPreview> {
  const gateway = createAiGateway(withDefaultContext());
  const { dashboard } = await gateway.getStatus();
  const project = dashboard.projects.find(
    (candidate) => candidate.repo_name === input.repo,
  );
  if (!project) {
    throw new Error(
      `no tracked repository named ${JSON.stringify(input.repo)}`,
    );
  }
  const attention = project.tabs.find(
    (tab) => tab.status === "needs_attention",
  );
  const focused = project.tabs.find((tab) => tab.is_focused);
  const tab = attention ?? focused ?? project.tabs[0];
  if (tab) {
    return { target: "agent-tab", browser: tab.browser };
  }
  return { target: "editor" };
}

/** The confirmation's Target line (metadata-only — browser, never a title). */
function targetValue(preview: FocusPreview): string {
  if (preview.target === "agent-tab") {
    return i18n._({
      id: "aiToolTargetTab",
      message: "agent tab in {browser}",
      values: { browser: preview.browser ?? "" },
    });
  }
  return i18n._({ id: "aiToolTargetEditor", message: "the editor" });
}

/**
 * A2: the confirmation runs before the tool and never resolves
 * `undefined` for a resolvable repository — focus is always confirmed.
 * The signature is the exact one-argument `Tool.Confirmation<Input>` host
 * contract; the suites reach the fake daemon through the module-level
 * default context, not through an extra parameter.
 */
export const confirmation: Tool.Confirmation<Input> = async (input) => {
  const preview = await previewFocus(input);
  return {
    message: i18n._({
      id: "aiToolFocusConfirm",
      message: "Focus the agent work for {repo}?",
      values: { repo: input.repo },
    }),
    info: [
      {
        name: i18n._({ id: "aiToolInfoRepository", message: "Repository" }),
        value: input.repo,
      },
      {
        name: i18n._({ id: "aiToolInfoTarget", message: "Target" }),
        value: targetValue(preview),
      },
    ],
  };
};

/** The confirmed tool body: performs the focus through the real gateway. */
export default async function focusRepo(
  input: Input,
  context?: AiToolContext,
): Promise<string> {
  const gateway = createAiGateway(withDefaultContext(context));
  const outcome = await gateway.focusWorkspace(input.repo);
  return i18n._({
    id: "aiToolFocusDone",
    message: "Focused {repo}: {detail}",
    values: { repo: input.repo, detail: outcome.detail },
  });
}
