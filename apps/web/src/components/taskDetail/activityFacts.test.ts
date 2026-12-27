// @vitest-environment node

import { describe, expect, it } from "vitest";

import type { ActivityItem, ReasoningData } from "../../api/types";
import {
  activityDisplayTime,
  activityLabel,
  formatDuration,
  activityPreview,
  activityTimeSourceLabel,
  backgroundFailureStatus,
  batchPreview,
  isBackgroundTaskError,
  isMetadataOnlyReasoning,
  matchesSearch,
  reasoningGroupMeta,
  reasoningText,
  reportedError,
  structuredInput,
  validActivityTimeMs,
} from "./activityFacts";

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

it("condenses command previews while preserving the original input for search and expansion", () => {
  const input = { command: "/bin/zsh -c 'cargo test'", cwd: "/repo" };
  const item: ActivityItem = { seq: 3, kind: "toolCall", data: { name: "run", status: "completed", input } };
  expect(activityPreview(item)).toBe("cargo test");
  expect(matchesSearch(item, "/repo")).toBe(true);
  expect(structuredInput(input)).toContain("/bin/zsh -c");
  expect(activityPreview({ ...item, data: { ...item.data, input: { count: 2 } } })).toBe('{"count":2}');
});

describe("background task failure classification", () => {
  it("marks only explicit native failure statuses as errors", () => {
    const background = (reportedStatus: string | null | undefined): ActivityItem => ({
      seq: 1,
      kind: "backgroundTask",
      data: { taskId: "bg", status: "completed", reportedStatus },
    });
    for (const status of ["failed", "FAILURE", " error ", "cancelled", "timed_out", "killed"]) {
      expect(backgroundFailureStatus(background(status))).toBe(status.trim());
      expect(isBackgroundTaskError(background(status))).toBe(true);
      expect(reportedError(background(status))).toBe(true);
    }
    for (const status of [undefined, null, "", "   ", "completed", "success", "in_progress", "paused"]) {
      expect(backgroundFailureStatus(background(status))).toBeNull();
      expect(isBackgroundTaskError(background(status))).toBe(false);
      expect(reportedError(background(status))).toBe(false);
    }
    // Incomplete is an unknown ending, never inferred to be a failure.
    expect(
      reportedError({ seq: 1, kind: "backgroundTask", data: { taskId: "bg", status: "incomplete" } }),
    ).toBe(false);
    expect(
      reportedError({
        seq: 1,
        kind: "backgroundTask",
        data: { taskId: "bg", status: "incomplete", reportedStatus: "failed" },
      }),
    ).toBe(true);
  });
});

describe("unknown system and reasoning presentation facts", () => {
  it("presents unfamiliar system subtypes without promoting unknown fields", () => {
    const system: ActivityItem = {
      seq: 1,
      kind: "unknown",
      sourceType: "system",
      sourceSubtype: "compaction_start",
      data: { count: 2 },
    };
    expect(activityLabel(system)).toBe("Unknown system event");
    expect(activityPreview(system)).toBe("system · compaction_start");
    expect(matchesSearch(system, "compaction_start")).toBe(true);

    const generic: ActivityItem = {
      seq: 2,
      kind: "unknown",
      sourceType: "new_event",
      sourceSubtype: "detail",
      data: { count: 1 },
    };
    expect(activityLabel(generic)).toBe("Unknown event");
    expect(activityPreview(generic)).toBe("new_event · detail");
  });

  it("keeps metadata-only reasoning honest and aggregates only complete metadata", () => {
    const first: ActivityItem = {
      seq: 1,
      kind: "reasoning",
      data: { status: "completed", durationMs: 1200, estimatedTokens: 40 },
    };
    const second: ActivityItem = {
      seq: 2,
      kind: "reasoning",
      data: { status: "completed", durationMs: 800, estimatedTokens: 10 },
    };
    const missing: ActivityItem = {
      seq: 3,
      kind: "reasoning",
      data: { status: "completed", durationMs: 500 },
    };
    expect(isMetadataOnlyReasoning(first)).toBe(true);
    expect(activityPreview(first)).toBe("No summary supplied · 1.2s · ~40 tokens");
    expect(matchesSearch(first, "~40 tokens")).toBe(true);
    expect(reasoningGroupMeta([first, second])).toEqual(["2.0s", "~50 tokens"]);
    expect(reasoningGroupMeta([first, missing])).toEqual(["1.7s"]);
    expect(
      isMetadataOnlyReasoning({
        seq: 4,
        kind: "reasoning",
        data: { status: "completed", displaySummary: "Provider summary" },
      }),
    ).toBe(false);
  });
});

it("formats single durations with the shared compact formatter", () => {
  expect(formatDuration(5_300)).toBe("5.3s");
  expect(formatDuration(60_000)).toBe("1m");
  expect(formatDuration(65_000)).toBe("1m 5s");
  expect(formatDuration(-1)).toBeNull();
});

describe("activity time source preference", () => {
  it("prefers valid native source time, then first Hub receipt time, and keeps invalid values unknown", () => {
    expect(activityDisplayTime({ timestampMs: 100, receivedAtMs: 200 })).toEqual({ ms: 100, source: "source" });
    expect(activityDisplayTime({ receivedAtMs: 200 })).toEqual({ ms: 200, source: "receipt" });
    expect(activityDisplayTime({ timestampMs: -1, receivedAtMs: 200 })).toEqual({ ms: 200, source: "receipt" });
    expect(activityDisplayTime({ timestampMs: Number.NaN, receivedAtMs: 200 })).toEqual({ ms: 200, source: "receipt" });
    expect(activityDisplayTime({ timestampMs: 100 })).toEqual({ ms: 100, source: "source" });
    expect(activityDisplayTime({})).toBeNull();
    expect(validActivityTimeMs(0)).toBe(true);
    expect(validActivityTimeMs(9_000_000_000_000_000)).toBe(false);
    expect(activityTimeSourceLabel("source")).toBe("Source time");
    expect(activityTimeSourceLabel("receipt")).toBe("Hub receipt time");
    expect(activityTimeSourceLabel(null)).toBe("Sequence order");
  });
});


it("shortens workspace paths in previews only and names the files in a batch", () => {
  const path = "/work/long-task-directory/repo/apps/web/src/components/Header.tsx";
  const read: ActivityItem = { seq: 1, kind: "toolCall", data: { name: "Read", status: "completed", input: { path } } };
  expect(activityPreview(read)).toBe("Header.tsx · …/src/components/");
  expect(matchesSearch(read, "long-task-directory")).toBe(true);
  expect(batchPreview([read, { ...read, seq: 2, data: { ...read.data, input: { file_path: "src/styles.css" } } }], "read"))
    .toBe("Header.tsx · styles.css");
});
