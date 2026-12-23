import { i18n } from "../i18n";
import type { ProjectWorkspace } from "@context-braid/client";
import { editorMeta } from "../brandIcons";
import { formatCommitAge, shortenHomePath } from "./ages";
import { sanitizeMarkdownText } from "./titles";
import type { SessionRowViewModel } from "./rows";

/** The Raycast appearance the detail renders for (M104 T2). */
export type ChartAppearance = "light" | "dark";

/** The Git metadata tag label (localized dirty-file count or "Clean"). */
export function gitStatusLabel(proj: ProjectWorkspace): string {
  return proj.dirty_files > 0
    ? i18n._({
        id: "oPhHLf",
        message: "{0, plural, one {# modified} other {# modified}}",
        values: {
          0: proj.dirty_files,
        },
      })
    : i18n._({
        id: "FsGJXJ",
        message: "Clean",
      });
}

/**
 * Picks the commit-velocity chart path for the Raycast appearance (M104 T2:
 * "Retina/dark-mode charts from the graphics service (M109, integrated when
 * it lands)"). The M109 `GraphicsService` renders light/dark variants as
 * distinct content-addressed cache entries; the dark path rides the wire
 * additively (`sparkline_png_path_dark`), and an empty dark path — an older
 * daemon that predates the field — falls back to the light chart honestly
 * instead of rendering nothing (INV-15: degrade, never guess).
 */
export function chartForAppearance(
  proj: Pick<
    ProjectWorkspace,
    "sparkline_png_path" | "sparkline_png_path_dark"
  >,
  appearance: ChartAppearance,
): string {
  if (appearance === "dark") {
    return proj.sparkline_png_path_dark || proj.sparkline_png_path;
  }
  return proj.sparkline_png_path;
}

/**
 * Detail-pane markdown builder (M104 T1 session-centric redesign,
 * `docs/milestones/M104.md`: "detail shows turn timeline, artifact list and
 * context actions" — the repo-level git data moved to the section header
 * (`view-model/repoHeader`), so the pane stops repeating it for every tab
 * row). The pane keeps the session activity callout, the M109 graphics
 * service's content-addressed chart (T2) and the single HEAD context line;
 * the timeline markdown arrives prebuilt from `view-model/turnTimeline`.
 * `appearance` selects the chart variant (T2); components pass Raycast's
 * `environment.appearance`, tests pass the variant under test explicitly.
 */
export function buildDetailMarkdown(
  proj: ProjectWorkspace,
  row: SessionRowViewModel,
  timelineMarkdown: string | null = null,
  nowMs: number = Date.now(),
  appearance: ChartAppearance = "light",
): string {
  const favEditor = editorMeta(proj.favorite_editor);
  const activityCallout = row.isEditor
    ? `> **${favEditor.label}** · \`${shortenHomePath(proj.repo_path)}\``
    : row.workingAction
      ? row.taskDetail
        ? `> **${row.workingAction}**  \n> *${row.taskDetail}*`
        : `> **${row.workingAction}**`
      : row.taskDetail
        ? `> **${row.role.name}** — ${row.taskDetail}`
        : `\`${shortenHomePath(proj.repo_path)}\``;

  const commitAge = formatCommitAge(proj.last_commit_ts, nowMs / 1000);
  const cleanCommitMsg = sanitizeMarkdownText(proj.last_commit_msg, 56);
  const commitLine = proj.last_commit_sha
    ? `**HEAD** \`${proj.last_commit_sha}\` · ${cleanCommitMsg}${commitAge ? ` *(${commitAge})*` : ""}`
    : "";

  const chartPath = chartForAppearance(proj, appearance);
  const chartImage = chartPath ? `![](file://${chartPath})` : "";

  return [activityCallout, chartImage, commitLine, timelineMarkdown]
    .filter(Boolean)
    .join("\n\n");
}
