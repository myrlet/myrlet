// @vitest-environment node

import { describe, expect, it } from "vitest";
import { executionChips, roleTagOf, sessionIdOf, timeBreakdown, tokenUsageSummary } from "./contextFacts";

describe("Task context derivations", () => {
  it("splits only observed timing spans into a bounded tick breakdown", () => {
    expect(timeBreakdown(10_000, { tools: null, wait: null, queue: null })).toBeNull();
    const split = timeBreakdown(10_000, { tools: 4_000, wait: 2_000, queue: null });
    expect(split?.totalMs).toBe(12_000);
    expect(split?.ticks).toHaveLength(28);
    expect(split?.parts.map(part => [part.label, part.pct])).toEqual([
      ["Model / I/O", 50],
      ["Tools", 33],
      ["Idle", 17],
    ]);
    expect(timeBreakdown(100, { tools: 200, wait: 0, queue: 0 })).toBeNull();
  });

  it("keeps missing token counters absent instead of zero", () => {
    expect(tokenUsageSummary(null)).toEqual({ tokens: null, summary: null, cacheHitPct: null });
    expect(tokenUsageSummary({ inputTokens: null, outputTokens: null, cacheReadTokens: 50, cacheWriteTokens: null, reasoningTokens: null }))
      .toEqual({ tokens: 50, summary: "50 tok", cacheHitPct: 100 });
    expect(tokenUsageSummary({ inputTokens: 100, outputTokens: 20, cacheReadTokens: 100, cacheWriteTokens: 100, reasoningTokens: null }))
      .toEqual({ tokens: 320, summary: "320 tok", cacheHitPct: 33 });
  });

  it("omits unprovided execution chips and only shows tool time without a breakdown", () => {
    expect(executionChips({
      endOutcome: "completed",
      toolsMs: 1_500,
      hasTimeBreakdown: false,
      timeout: null,
      preferredModel: "group/model",
      requiredCapabilities: ["gpu"],
    })).toEqual([
      { label: "Outcome", value: "Completed" },
      { label: "Tool time", value: "1.5s" },
      { label: "Pref model", value: "group/model", mono: true },
      { label: "Cap", value: "gpu", mono: true },
    ]);
    expect(executionChips({
      endOutcome: null, toolsMs: 1_500, hasTimeBreakdown: true, timeout: "5m", preferredModel: null, requiredCapabilities: [],
    })).toEqual([{ label: "Timeout", value: "5m" }]);
  });

  it("reads the first Role tag and trims the Harness session id", () => {
    expect(roleTagOf(["dev", "role:dev-claude", "role:other"])).toBe("dev-claude");
    expect(roleTagOf(["dev"])).toBeNull();
    expect(sessionIdOf({ sessionId: "  abc  " })).toBe("abc");
    expect(sessionIdOf({ sessionId: "   " })).toBeNull();
    expect(sessionIdOf(null)).toBeNull();
  });
});
