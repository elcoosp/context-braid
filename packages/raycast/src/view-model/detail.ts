import { i18n } from "../i18n";
import type { ProjectWorkspace } from "@context-braid/client";
import { editorMeta } from "../brandIcons";
import { formatCommitAge, shortenHomePath } from "./ages";
import { sanitizeMarkdownText } from "./titles";
import type { SessionRowViewModel } from "./rows";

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
 * Detail-pane markdown builder (M101 T1 — extracted from the cockpit, M101
 * T4: behaviour identical). Assembles the exact markdown the pre-M101
 * cockpit built inline for `List.Item.Detail`.
 */
export function buildDetailMarkdown(
  proj: ProjectWorkspace,
  row: SessionRowViewModel,
  nowMs: number = Date.now(),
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

  const prsBlock =
    proj.recent_prs && proj.recent_prs.length > 0
      ? [
          `**${i18n._({
            id: "so-RxJ",
            message: "Recently Merged PRs",
          })}**`,
          ...proj.recent_prs.slice(0, 3).map((pr) => {
            const rawPr = sanitizeMarkdownText(pr.title, 44);
            return pr.url
              ? `[#${pr.number}](${pr.url}) ${rawPr}`
              : `\`#${pr.number}\` ${rawPr}`;
          }),
        ].join("  \n")
      : "";

  const chartImage = proj.sparkline_png_path
    ? `![](file://${proj.sparkline_png_path})`
    : "";

  return [
    `## ${proj.repo_name}`,
    activityCallout,
    chartImage,
    commitLine,
    prsBlock,
  ]
    .filter(Boolean)
    .join("\n\n");
}
