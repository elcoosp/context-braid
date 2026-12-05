/**
 * Pure builder for the ⌘U "Copy Agent ZIP Drop Prompt" action (M0 H-001).
 *
 * Pinned by `docs/milestones/M0.md` H-001: "add unit test asserting the URL
 * matches `^https://uploads\\.github\\.com/repos/[^/]+/[^/]+/releases/\\d+/assets\\?name=`".
 * The old code built the URL as a *string containing JavaScript array source*
 * (`["https", ":", …].join("")`), so the copied command targeted a literal
 * `["https",…]` text and `repo`/`releaseId` were never interpolated.
 */

export interface DropConfig {
  repo?: string;
  release_id?: number | string;
  token?: string;
}

/** The upload endpoint for a release asset upload (H-001: template literal). */
export function buildUploadUrl(
  repo: string,
  releaseId: string | number,
): string {
  return `https://uploads.github.com/repos/${repo}/releases/${releaseId}/assets?name=$ZIP_NAME`;
}

/** The `curl` upload command embedded in the prompt (single line per flag). */
export function buildUploadCommand(
  repo: string,
  releaseId: string | number,
  token: string,
): string {
  const url = buildUploadUrl(repo, releaseId);
  return [
    "curl -fsSL -X POST",
    `  -H "Authorization: Bearer ${token}"`,
    '  -H "Accept: application/vnd.github+json"',
    '  -H "X-GitHub-Api-Version: 2022-11-28"',
    '  -H "Content-Type: application/zip"',
    '  --data-binary "@/tmp/$ZIP_NAME"',
    `  "${url}"`,
  ].join(" \\\n");
}

export function sanitizeRepoSlug(repoName: string): string {
  return repoName.replace(/[^a-zA-Z0-9._-]+/g, "-") || "project";
}

export function sanitizeDropRepo(raw: string | undefined): string {
  return (raw ?? "").replace(/^\/+/, "").trim();
}

export interface PromptInputs {
  repoName: string;
  config: DropConfig;
}

/** Builds the full agent-facing drop prompt (pure; disk reads stay in the UI layer). */
export function buildAgentZipDropPrompt({
  repoName,
  config,
}: PromptInputs): string {
  const safeRepo = sanitizeRepoSlug(repoName);
  const repo = sanitizeDropRepo(config.repo) || "<OWNER/REPO>";
  const releaseId =
    config.release_id != null ? String(config.release_id) : "<RELEASE_ID>";
  const token = config.token?.trim() || "<GITHUB_TOKEN>";

  const curlCmd = buildUploadCommand(repo, releaseId, token);

  return [
    `When you finish generating the deliverable archive for project **${repoName}**, package it as a standard \`.zip\` file named \`${safeRepo}--$(date +%Y%m%d-%H%M%S).zip\` and upload it to the dedicated **ContextBraid Drop Inbox** repository (\`${repo}\`, release ID \`${releaseId}\`) — DO NOT change the upload repository to \`${repoName}\`:`,
    "",
    "```bash",
    `ZIP_NAME="${safeRepo}--$(date +%Y%m%d-%H%M%S).zip"`,
    `# Package your deliverable into /tmp/$ZIP_NAME excluding .git (example: zip -r "/tmp/$ZIP_NAME" . -x "*.git*")`,
    `# IMPORTANT: Upload strictly to ${repo} release ${releaseId} (not the ${repoName} repo)`,
    curlCmd,
    "```",
    "",
    "ContextBraid will automatically detect turn completion, download the ZIP into `~/Downloads`, delete the temporary release asset, and trigger a macOS notification when your work arrives.",
  ].join("\n");
}
