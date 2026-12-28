// @vitest-environment node

import { describe, expect, it } from "vitest";

import { makeDeliverable } from "../test/fixtures";
import { hasResult, hasResultMarkdown } from "./taskResult";

function withResult(markdown: string | null) {
  return {
    deliverable: makeDeliverable({
      result:
        markdown === null
          ? null
          : { markdown, sha256: "a".repeat(64), recordedAtMs: 1 },
    }),
  };
}

describe("hasResult", () => {
  it("requires readable Markdown, not a SHA or whitespace", () => {
    expect(hasResult(withResult(null))).toBe(false);
    expect(hasResult(withResult(""))).toBe(false);
    expect(hasResult(withResult("  \n "))).toBe(false);
    expect(hasResult(withResult("# Report"))).toBe(true);
  });

  it("treats an empty body as having no readable Result even when a digest exists", () => {
    const task = makeDeliverable({
      result: { markdown: "  \n", sha256: "a".repeat(64), recordedAtMs: 1 },
    });
    expect(hasResult({ deliverable: task })).toBe(false);
    expect(task.result !== null && hasResultMarkdown(task.result.markdown)).toBe(false);
  });
});
