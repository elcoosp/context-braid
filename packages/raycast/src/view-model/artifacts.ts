import type { Artifact, ArtifactPreviewResult } from "@context-braid/client";

/**
 * The Artifacts command's pure shaping (M139 T1/T3,
 * `docs/milestones/M139.md`): the row/accessory projections, the
 * repo/session/kind/state filters and the search the command renders, plus
 * the bounded preview payload's detail-markdown shaping. INV-15 (honest
 * state): a pending verdict says "uninspected", an `unsupported` preview
 * says so — nothing here fabricates content the daemon did not send.
 */

/** One list row: the wire document plus the derived repo label. */
export interface ArtifactRow {
  artifact: Artifact;
  repoLabel: string;
}

export interface ArtifactFilter {
  query: string;
  kind: "all" | Artifact["kind"];
  state: "all" | Artifact["state"];
}

/** The M134 verdict vocabulary as the honest list badge. */
export interface SafetyBadge {
  value: "safe" | "review" | "blocked" | "uninspected";
  color: "green" | "yellow" | "red" | "secondaryText";
}

/** The `{repo}` segment of the capture name (the M133 inference). */
export function repoLabelOf(artifact: Artifact): string {
  const prefix = artifact.name.split("--")[0]?.trim() ?? "";
  return prefix.length > 0 ? prefix : "drop";
}

/** Byte sizes in the compact units the list accessories show. */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function safetyBadge(artifact: Artifact): SafetyBadge {
  switch (artifact.safety_report.verdict) {
    case "clean":
      return { value: "safe", color: "green" };
    case "suspicious":
      return { value: "review", color: "yellow" };
    case "blocked":
      return { value: "blocked", color: "red" };
    default:
      return { value: "uninspected", color: "secondaryText" };
  }
}

/** The lifecycle state as the honest tag (INV-15: the row says where it is). */
export function stateTag(artifact: Artifact): string {
  return artifact.state;
}

export function filterArtifacts(
  rows: ArtifactRow[],
  filter: ArtifactFilter,
): ArtifactRow[] {
  const query = filter.query.trim().toLowerCase();
  return rows.filter(({ artifact, repoLabel }) => {
    if (filter.kind !== "all" && artifact.kind !== filter.kind) return false;
    if (filter.state !== "all" && artifact.state !== filter.state) return false;
    if (query.length === 0) return true;
    const haystack = [
      artifact.name,
      repoLabel,
      artifact.source.session ?? "",
      artifact.source.platform,
      artifact.location.repo ?? "",
    ]
      .join(" ")
      .toLowerCase();
    return haystack.includes(query);
  });
}

/** The bounded preview payload as the detail pane's markdown (INV-13). */
export function previewDetail(preview: ArtifactPreviewResult): string {
  if (preview.preview_kind === "tree") {
    // The daemon's tree payload may omit the entries list (the typed
    // optional the M129 round-3 typecheck gate surfaced): an absent list
    // renders as the honest empty tree, never a crash (INV-15).
    const entries = preview.entries ?? [];
    const lines = entries.map((entry) =>
      entry.is_dir
        ? `- ${entry.name}`
        : `- ${entry.name} (${formatBytes(entry.size)})`,
    );
    const header = preview.entries_truncated
      ? `Showing the first ${entries.length} of ${preview.total_entries.toLocaleString(
          "en-US",
        )} entries`
      : `${preview.total_entries} entries`;
    return [header, "", ...lines].join("\n");
  }
  if (preview.preview_kind === "unsupported") {
    return "Binary content — the daemon serves no preview for this file.";
  }
  const body = preview.text ?? "";
  const note = preview.text_truncated
    ? `_Truncated at the ${Math.round((body.length ?? 0) / 1024)} KiB preview budget._\n\n`
    : "";
  return `${note}${body}`;
}

/** The human kind label for the detail metadata. */
export function kindLabel(kind: Artifact["kind"]): string {
  switch (kind) {
    case "archive":
      return "Archive";
    case "patch":
      return "Patch";
    case "file":
      return "File";
    case "code_block":
      return "Code block";
    case "context_pack":
      return "Context pack";
  }
}
