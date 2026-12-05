import { describe, expect, it } from "vitest";
import {
  CLIPBOARD_AUTO_CLEAR_SECONDS,
  judgeTokenScope,
  tokenRiskMessage,
} from "./dropSafety";

describe("dropSafety (M0 H-002)", () => {
  it("refuses classic tokens with repo-wide scopes", () => {
    expect(judgeTokenScope({ "x-oauth-scopes": "repo, read:org" }).kind).toBe(
      "refuse",
    );
    expect(judgeTokenScope({ "x-oauth-scopes": "*" }).kind).toBe("refuse");
    expect(judgeTokenScope({ "x-oauth-scopes": "admin:org, gist" }).kind).toBe(
      "refuse",
    );
  });

  it("accepts fine-grained tokens (no scope echo) and narrow scopes", () => {
    expect(judgeTokenScope({}).kind).toBe("ok");
    expect(judgeTokenScope({ "x-oauth-scopes": "" }).kind).toBe("ok");
    expect(judgeTokenScope({ "x-oauth-scopes": "gist, workflow" }).kind).toBe(
      "ok",
    );
  });

  it("auto-clear delay is 120 s per the H-002 fix", () => {
    expect(CLIPBOARD_AUTO_CLEAR_SECONDS).toBe(120);
  });

  it("the confirmation dialog names the risk explicitly", () => {
    const { title, message } = tokenRiskMessage("elcoosp/drop-inbox", "42");
    expect(title).toMatch(/token/i);
    expect(message).toContain("third-party AI chat");
    expect(message).toContain("concealed");
    expect(message).toContain("auto-clears");
    expect(message).toContain("120");
  });
});
