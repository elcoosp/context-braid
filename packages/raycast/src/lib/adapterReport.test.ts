import { describe, expect, it } from "vitest";
import { buildAdapterReportPayload } from "./adapterReport";

/**
 * The M37 report payload builder (M101 T2): deterministic shape, local-only
 * (INV-08) — the copied text must carry the adapter identity, the failure
 * state and a JSON fixture block.
 */
describe("lib/adapterReport", () => {
  it("builds a reviewable report payload for a degraded adapter", () => {
    const payload = buildAdapterReportPayload(
      {
        adapter_id: "zai",
        state: "degraded",
        failed_checks: ["thinking_selector"],
      },
      { url: "https://chat.z.ai/c/1" },
    );
    expect(payload).toContain("Z.ai");
    expect(payload).toContain("degraded");
    expect(payload).toContain("thinking_selector");
    expect(payload).toContain("```json");
  });

  it("falls back to the raw adapter id for unknown adapters", () => {
    const payload = buildAdapterReportPayload(
      { adapter_id: "unknown-adapter", state: "blind", failed_checks: [] },
      { url: "https://example.com" },
    );
    expect(payload).toContain("unknown-adapter");
    expect(payload).toContain("blind");
  });
});
