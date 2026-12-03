/**
 * Lead fact and Result excerpt rules.
 *
 * These pin the two things the desktop surfaces must never do: show a
 * timestamp the source did not carry, or turn a missing Result into a verdict.
 */

import { describe, expect, it } from "vitest";

import { makeTaskRecord } from "../test/fixtures";
import {
  boundExcerpt,
  buildTaskLeadFact,
  excerptMarkdown,
} from "./taskLeadFact";

describe("excerptMarkdown", () => {
  it("prefers the first prose paragraph and strips common Markdown", () => {
    const markdown = [
      "# Summary",
      "",
      "**Implemented** the [import flow](https://example.com).",
      "",
      "```sh",
      "npm test",
      "```",
    ].join("\n");

    expect(excerptMarkdown(markdown)).toBe("Implemented the import flow.");
  });

  it("keeps the continuation of a soft-wrapped report paragraph", () => {
    expect(excerptMarkdown("# Report\n\nCommitted locally, but\nthe branch was not pushed.\n\nFurther notes.")).toBe(
      "Committed locally, but the branch was not pushed.",
    );
  });

  it("ignores code-only Results and bounds long prose", () => {
    expect(excerptMarkdown("```sh\nrm -rf build\n```")).toBeNull();

    const excerpt = excerptMarkdown("A".repeat(200), 40);
    expect(excerpt).not.toBeNull();
    expect(excerpt?.endsWith("…")).toBe(true);
    expect(excerpt?.length).toBeLessThanOrEqual(41);
  });

  it("collapses whitespace without inventing content", () => {
    expect(boundExcerpt("  a   short\n fact  ")).toBe("a short fact");
  });
});

describe("buildTaskLeadFact", () => {
  it("leads a finished Task with the actual Result text and its recorded time", () => {
    const task = makeTaskRecord("task-result", {
      status: "finished",
      finishedAtMs: 1_700_000_100_000,
      resultMarkdown: "# Summary\n\nImplemented the requested change.",
      resultSha256: "abc",
      resultRecordedAtMs: 1_700_000_050_000,
    });

    const fact = buildTaskLeadFact(task, null);

    expect(fact.source).toBe("result");
    expect(fact.sourceLabel).toBe("HARNESS RESULT");
    expect(fact.text).toBe("Implemented the requested change.");
    expect(fact.timestampMs).toBe(1_700_000_050_000);
    expect(fact.timestampLabel).toBe("记录于");
  });

  it("keeps a finished Task without a Result honest", () => {
    const task = makeTaskRecord("task-no-result", {
      status: "finished",
      finishedAtMs: 1_700_000_100_000,
      updatedAtMs: 1_700_000_100_000,
    });

    const fact = buildTaskLeadFact(task, null);

    expect(fact.source).toBe("hub");
    expect(fact.headline).toBe("已结束");
    expect(fact.text).toContain("未记录 Result");
    expect(fact.timestampMs).toBe(1_700_000_100_000);
    expect(fact.timestampLabel).toBe("结束于");
    expect(fact.text).not.toMatch(/success|failed|completed/i);
  });

  it("uses reported Harness Progress for a dispatched Task without a Result", () => {
    const task = makeTaskRecord("task-dispatched", {
      status: "dispatched",
      updatedAtMs: 1_700_000_100_000,
      progress: [
        { index: 1, title: "Read the repository", status: "done" },
        { index: 2, title: "Apply the fix", status: "running", detail: "Editing the handler." },
      ],
    });

    const fact = buildTaskLeadFact(task, {
      resolvedSteps: 1,
      totalSteps: 2,
      percentage: 50,
      estimatedRemainingMs: null,
    });

    expect(fact.source).toBe("harness");
    expect(fact.sourceLabel).toBe("HARNESS PROGRESS");
    expect(fact.headline).toBe("Step 2 · Apply the fix");
    expect(fact.text).toBe("Editing the handler.");
    // No recorded-at stamp exists for a Progress step.
    expect(fact.timestampMs).toBeNull();
  });

  it("falls back to Activity evidence when nothing else was reported", () => {
    const task = makeTaskRecord("task-activity", {
      status: "dispatched",
      activityCount: 7,
      updatedAtMs: 1_700_000_100_000,
    });

    const fact = buildTaskLeadFact(task, null);

    expect(fact.source).toBe("hub");
    expect(fact.text).toContain("7");
    expect(fact.text).toContain("Activity");
    expect(fact.timestampMs).toBe(1_700_000_100_000);
    expect(fact.timestampLabel).toBe("更新于");
  });

  it("keeps the cancellation answer and reason as the lead fact", () => {
    const task = makeTaskRecord("task-cancelled", {
      status: "cancelled",
      cancelState: "uncertain",
      cancelReason: "Attempt superseded by a later retry of the same Task",
      updatedAtMs: 1_700_000_100_000,
    });

    const fact = buildTaskLeadFact(task, null);

    expect(fact.kind).toBe("cancel");
    expect(fact.headline).toBe("Cancel uncertain");
    expect(fact.text).toBe("被后续重试取代");
    expect(fact.timestampMs).toBe(1_700_000_100_000);
  });
});
