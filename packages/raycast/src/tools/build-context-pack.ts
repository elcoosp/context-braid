/**
 * M200 T1/A2 — the `build-context-pack` Raycast AI tool
 * (`docs/milestones/M200.md` T1: "Raycast AI tools (read-only status,
 * focus, build pack) with confirmations for actions"; A2: "State-changing
 * tools always confirm").
 *
 * The pack tool hands repository content to the AI host — the
 * privacy-relevant export — so the module declares the real
 * `Tool.Confirmation` export naming the repository, the bounded size
 * (files included, exclusions, budget) and nothing of the content
 * itself. The build rides the read-scope `pack.build` seam with the
 * repo path resolved from the same dashboard the confirmation read.
 */
import type { Tool } from "@raycast/api";

import { i18n } from "../i18n";
import {
  createAiGateway,
  withDefaultContext,
  type AiToolContext,
  type PackOutcome,
} from "../lib/aiTools";

/** The tool input: the repository to pack plus the optional budget knob. */
interface Input {
  /** The repository name (the daemon's discovery name, not a path). */
  repo: string;
  /** The token budget; the M145 A1 default (30 k) rides when omitted. */
  max_tokens?: number;
}

/** Resolves the pack without building (the confirmation's metadata read). */
async function previewPack(
  input: Input,
): Promise<{ repoName: string; excludedHint: boolean }> {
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
  return {
    repoName: project.repo_name,
    excludedHint: input.max_tokens !== undefined,
  };
}

/**
 * A2: the confirmation names the export before any content moves — the
 * repository, the budget the AI requested, and the fact that repository
 * content leaves the machine to the AI host. Signature: the exact
 * one-argument `Tool.Confirmation<Input>` host contract.
 */
export const confirmation: Tool.Confirmation<Input> = async (input) => {
  const preview = await previewPack(input);
  return {
    message: i18n._({
      id: "aiToolPackConfirm",
      message: "Build a context pack of {repo} and share it with the AI?",
      values: { repo: preview.repoName },
    }),
    info: [
      {
        name: i18n._({ id: "aiToolInfoRepository", message: "Repository" }),
        value: preview.repoName,
      },
      {
        name: i18n._({ id: "aiToolInfoPackBudget", message: "Pack budget" }),
        value: preview.excludedHint
          ? i18n._({
              id: "aiToolPackBudgetTokens",
              message: "{tokens} tokens (bounded M145 builder)",
              values: { tokens: String(input.max_tokens) },
            })
          : i18n._({
              id: "aiToolPackBudgetDefault",
              message: "the M145 default (30k tokens, bounded)",
            }),
      },
    ],
  };
};

/** The confirmed tool body: builds the pack through the real seam. */
export default async function buildContextPack(
  input: Input,
  context?: AiToolContext,
): Promise<string> {
  const gateway = createAiGateway(withDefaultContext(context));
  const pack: PackOutcome = await gateway.buildPack(
    input.repo,
    input.max_tokens,
  );
  const header = i18n._({
    id: "aiToolPackDone",
    message:
      "Context pack for {repo} — {files} files, {excluded} budget exclusions, sha256 {sha}:",
    values: {
      repo: input.repo,
      files: String(pack.file_count),
      excluded: String(pack.excluded_count),
      sha: pack.sha256.slice(0, 12),
    },
  });
  return `${header}\n\n${pack.content}`;
}
