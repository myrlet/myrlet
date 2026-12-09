import { describe, expect, it } from "vitest";

import type { ActivityItem, ReasoningData } from "../../api/types";
import { activityPreview, reasoningText } from "./activityFacts";

describe("reasoning previews", () => {
  it("bounds the collapsed preview while the expanded body keeps the full text", () => {
    const long = "thinking ".repeat(2_000);
    const data: ReasoningData = { status: "completed", text: long };
    const item: ActivityItem = { seq: 1, kind: "reasoning", data };

    const preview = activityPreview(item);
    expect(preview).not.toBeNull();
    // The shared 400-character preview bound plus the ellipsis; the same string feeds the
    // row's tooltip, so the tooltip cannot carry the whole retained block either.
    expect(preview?.length).toBeLessThanOrEqual(401);
    expect(preview?.endsWith("…")).toBe(true);
    expect(reasoningText(data)).toBe(long);
  });
});
