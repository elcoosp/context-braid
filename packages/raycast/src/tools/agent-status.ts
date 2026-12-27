/**
 * M200 T1 — the `agent-status` Raycast AI tool
 * (`docs/milestones/M200.md`: "T1. Raycast AI tools (read-only status,
 * focus, build pack) with confirmations for actions"; A1: "Natural-language
 * questions in supported hosts return correct status from fixtures").
 *
 * The tool is the read-only member of the trio: it touches only the
 * read-scope catalogue methods (`dashboard.get`, `session.list`), so it
 * declares no `confirmation` export (A2's read-only class — Raycast runs
 * the confirmation, when present, before the tool). The reply is the
 * metadata-only markdown the AI host reads aloud; the natural-language
 * phrasing is the host's job, the correct status from the folded
 * dashboard is this module's.
 */

import { createAiGateway, type AiToolContext } from "../lib/aiTools";
import { composeStatusReply } from "../lib/statusReply";

/** The tool input: an optional repository narrow for "what is X doing?". */
interface Input {
  /** The repository name to narrow the status to; omit for the fleet. */
  repo?: string;
}

/**
 * The AI-callable tool body. The optional context (the suites' socket
 * override) is the only non-host parameter — the real host passes none.
 */
export default async function agentStatus(
  input: Input,
  context: AiToolContext = {},
): Promise<string> {
  const gateway = createAiGateway(context);
  const { dashboard, sessions } = await gateway.getStatus();
  return composeStatusReply({ dashboard, sessions, repo: input.repo });
}
