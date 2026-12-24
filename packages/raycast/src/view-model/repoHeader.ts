import { type Image } from "@raycast/api";
import type { ProjectWorkspace } from "@context-braid/client";
import { i18n } from "../i18n";
import { mainCiIcon } from "./status";
import { formatCommitAge } from "./ages";

/**
 * Repo-header view-model (M104 T1, `docs/milestones/M104.md`): the
 * section-per-repo header carries the repo-level accessories exactly once —
 * branch, dirty-file count, CI state and latest merged PR — as labelled
 * text, so the per-session rows and their detail pane stop repeating git
 * data (M104 §Why: "The detail pane repeats git data for every tab row").
 *
 * Accessibility (T3: "no color-only meaning"): the CI state and the PR ride
 * the header line as text labels with glyphs, never as colour alone.
 *
 * The wire (`ProjectWorkspace`, M6) does not carry ahead/behind counters —
 * the header renders the fields the dashboard actually ships; the deviation
 * is recorded in the delivery PR body (M104 T1 lists ahead/behind).
 */

/** Everything the repository section header renders. */
export interface RepoHeaderViewModel {
  /** The section title: the repository name. */
  title: string;
  /** The header accessory line (branch • dirty • CI • PR • windows • mute). */
  subtitle: string;
  /** The CI glyph + text label, `null` when the daemon reports no status. */
  ci: { label: string; icon: Image.ImageLike } | null;
  /** The latest merged PR label + tooltip, `null` when none. */
  pr: { label: string; tooltip: string } | null;
  /** Search keywords for the section (repo, branch, PR number). */
  keywords: string[];
  /** The age of the repository's last commit (header tooltip data). */
  lastCommitAge: string;
}

/** Builds the repo-header view model (pure, injectable clock). */
export function repoHeaderViewModel(
  proj: ProjectWorkspace,
  nowMs: number = Date.now(),
): RepoHeaderViewModel {
  const dirtyLabel =
    proj.dirty_files > 0
      ? i18n._({
          id: "oPhHLf",
          message: "{0, plural, one {# modified} other {# modified}}",
          values: {
            0: proj.dirty_files,
          },
        })
      : i18n._({
          id: "tcceNK",
          message: "clean",
        });
  const windowsLabel = i18n._({
    id: "qvv8aA",
    message: "{0, plural, one {# window} other {# windows}}",
    values: {
      0: proj.tabs.length,
    },
  });
  const mutedRemainingMin =
    (proj.muted_until_ms ?? 0) > nowMs
      ? Math.max(1, Math.ceil(((proj.muted_until_ms ?? 0) - nowMs) / 60000))
      : 0;
  const mutedLabel =
    mutedRemainingMin > 0
      ? i18n._({
          id: "8gx77c",
          message: "Muted {mutedRemainingMin}m",
          values: {
            mutedRemainingMin: mutedRemainingMin,
          },
        })
      : "";
  const ci = ciLabel(proj.main_ci_status);
  const pr = latestPr(proj);
  const sectionParts = [
    proj.git_branch ? `⎇ ${proj.git_branch}` : "",
    dirtyLabel,
    ci?.label ?? "",
    pr?.label ?? "",
    windowsLabel,
    mutedLabel,
  ].filter(Boolean);

  return {
    title: proj.repo_name,
    subtitle: sectionParts.join("  •  "),
    ci,
    pr,
    keywords: [proj.repo_name, proj.git_branch, pr?.label ?? ""].filter(
      Boolean,
    ),
    lastCommitAge: formatCommitAge(proj.last_commit_ts, nowMs / 1000),
  };
}

/** The CI state as a labelled glyph (T3: text plus glyph, never colour alone). */
function ciLabel(
  status: string,
): { label: string; icon: Image.ImageLike } | null {
  const icon = mainCiIcon(status);
  if (!icon) return null;
  const label =
    status === "success"
      ? i18n._({ id: "m104CiPassing", message: "CI passing" })
      : status === "failure"
        ? i18n._({ id: "m104CiFailing", message: "CI failing" })
        : i18n._({ id: "m104CiPending", message: "CI pending" });
  // M123 A2: the glyph comes from `mainCiIcon` (the generated token
  // table); the old ad-hoc success override is gone.
  return { label, icon };
}

/** The newest merged PR as a labelled accessory (T1). */
function latestPr(
  proj: ProjectWorkspace,
): { label: string; tooltip: string } | null {
  const pr = proj.recent_prs?.at(0);
  if (!pr) return null;
  return {
    label: `PR #${pr.number}`,
    tooltip: `#${pr.number} ${pr.title}`.slice(0, 80),
  };
}
