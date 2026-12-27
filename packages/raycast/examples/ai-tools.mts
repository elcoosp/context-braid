/**
 * M200 example — the three Raycast AI tools without Raycast
 * (`docs/milestones/M200.md`).
 *
 * Mounts the fixture corpus on the testkit's fake protocol-v2 daemon (a
 * real UDS server) and walks the exact calls the Raycast AI host makes:
 * the read-only `agent-status` question, the confirmed `focus-repo` act
 * (the confirmation's side-effect descriptors, then the focus) and the
 * confirmed `build-context-pack` export (the bounded-budget confirmation,
 * then the pack with its provenance hash). Every reply demonstrates the
 * metadata-only rule: no tab title, URL or snippet ever surfaces.
 *
 * Run from the repository root:
 *
 *     pnpm --filter context-braid-raycast run example:ai-tools
 * (or `node --experimental-strip-types packages/raycast/examples/ai-tools.mts`)
 */
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";

import * as statusMod from "../src/tools/agent-status.ts";
import * as focusMod from "../src/tools/focus-repo.ts";
import * as packMod from "../src/tools/build-context-pack.ts";
import { __setDefaultAiToolContext } from "../src/lib/aiTools.ts";
import { fixtures } from "../src/lib/aiTools.fixtures.ts";

/**
 * tsx's CJS interop wraps a module's `export default` once more than the
 * ESM semantics (`mod.default.default`); unwrap so the example calls the
 * exact function the Raycast AI host would.
 */
function toolFn<T>(mod: { default: unknown }): T {
  const d = mod.default as { default?: unknown };
  return (typeof d?.default === "function" ? d.default : mod.default) as T;
}

const statusTool = toolFn<(input: { repo?: string }) => Promise<string>>(statusMod);
const focusTool = toolFn<(input: { repo: string }) => Promise<string>>(focusMod);
const packTool = toolFn<(input: { repo: string; max_tokens?: number }) => Promise<string>>(packMod);
const focusConfirmation = focusMod.confirmation;
const packConfirmation = packMod.confirmation;

const daemon = new FakeBraidDaemon();
const socketPath = await daemon.start();
daemon.setSnapshot(fixtures.dashboard().projects);
daemon.setSessions(fixtures.sessionList());
daemon.setPack("/fixtures/braid-core", fixtures.packResult());
__setDefaultAiToolContext({ socketPath });

try {
  console.log("== agent-status (read-only, no confirmation declared) ==");
  console.log(await statusTool({}));
  console.log("", "== agent-status narrowed: what is braid-core doing? ==");
  console.log(await statusTool({ repo: "braid-core" }));

  console.log("", "== focus-repo (A2: the confirmation runs before the tool) ==");
  const focusConfirm = await focusConfirmation({ repo: "braid-core" });
  console.log("confirmation:", JSON.stringify(focusConfirm, null, 2));
  console.log("tool:", await focusTool({ repo: "braid-core" }));

  console.log("", "== build-context-pack (A2: the export is confirmed) ==");
  const packConfirm = await packConfirmation({ repo: "braid-core", max_tokens: 8192 });
  console.log("confirmation:", JSON.stringify(packConfirm, null, 2));
  const packReply = await packTool({ repo: "braid-core", max_tokens: 8192 });
  console.log("tool:", packReply.split("\n")[0], "…(pack body follows in the real host)");
} finally {
  __setDefaultAiToolContext({});
  await daemon.stop();
}
