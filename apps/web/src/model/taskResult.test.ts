import { describe, expect, it } from "vitest";

import { hasResult, hasResultMarkdown } from "./taskResult";

describe("hasResult", () => {
  it("requires readable Markdown, not a SHA or whitespace", () => {
    expect(hasResult({ resultMarkdown: null })).toBe(false);
    expect(hasResult({ resultMarkdown: "" })).toBe(false);
    expect(hasResult({ resultMarkdown: "  \n " })).toBe(false);
    expect(hasResult({ resultMarkdown: "# Report" })).toBe(true);
  });

  it("treats a SHA-only record as having no readable Result", () => {
    const task = { resultMarkdown: null, resultSha256: "a".repeat(64) };
    expect(hasResult(task)).toBe(false);
    expect(hasResultMarkdown(task.resultMarkdown)).toBe(false);
  });
});
