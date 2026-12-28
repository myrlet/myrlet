// @vitest-environment node

/** Pure edge cases of the Activity derivation helpers. */

import { describe, expect, it } from "vitest";

import type { ActivityItem, ActivityKind } from "../../api/types";
import {
  activityLabel,
  activityPreview,
  activityStatusLabel,
  archiveDownloadFilename,
  batchPreview,
  isMessagePlaceholder,
  matchesFilter,
  matchesSearch,
  reasoningGroupMeta,
  reasoningMeta,
  toolCategory,
} from "./activityFacts";

function item(kind: ActivityKind, data: unknown, seq = 1): ActivityItem {
  return { seq, kind, data } as ActivityItem;
}

describe("activity classification filters", () => {
  it("keeps placeholder messages and incomplete background tasks out of key milestones", () => {
    expect(isMessagePlaceholder(item("message", { role: "assistant", status: "completed", text: " \n\t" }))).toBe(true);
    expect(isMessagePlaceholder(item("message", { role: "assistant", status: "completed", text: "hello" }))).toBe(false);
    const incomplete = item("backgroundTask", { taskId: "bg", status: "incomplete" });
    expect(matchesFilter(incomplete, "key")).toBe(true);
    expect(matchesFilter(incomplete, "errors")).toBe(false);
    expect(matchesFilter(item("backgroundTask", { taskId: "bg", status: "completed" }), "key")).toBe(false);
    expect(matchesFilter(incomplete, "all")).toBe(true);
    expect(matchesFilter(incomplete, "tools")).toBe(false);
  });

  it("classifies tool categories from the Hub or a legacy native name", () => {
    expect(toolCategory({ name: "Bash", status: "completed" })).toBe("shell");
    expect(toolCategory({ name: "multi_edit", status: "completed" })).toBe("edit");
    expect(toolCategory({ name: "apply_patch", status: "completed" })).toBe("edit");
    expect(toolCategory({ name: "WebFetch", status: "completed" })).toBeNull();
    expect(toolCategory({ name: "Bash", status: "completed", category: "other" })).toBe("other");
  });

  it("includes shell and read calls in key milestones only when completed", () => {
    const read = item("toolCall", { name: "Read", status: "completed" });
    expect(matchesFilter(read, "key")).toBe(true);
    expect(matchesFilter(read, "edits")).toBe(false);
    expect(matchesFilter(item("toolCall", { name: "Bash", status: "completed" }), "tools")).toBe(true);
    expect(matchesFilter(item("toolCall", { name: "Write", status: "running" }), "edits")).toBe(true);
    expect(matchesFilter(item("toolCall", { name: "WebFetch", status: "completed" }), "key")).toBe(false);
  });
});

describe("activity labels, previews and search", () => {
  it("falls back to the kind label for blank tool names and keeps system unknown wording", () => {
    expect(activityLabel(item("toolCall", { name: "  ", status: "completed" }))).toBe("Tool");
    expect(activityLabel(item("toolCall", { name: " Bash ", status: "completed" }))).toBe("Bash");
    expect(activityLabel({ seq: 1, kind: "unknown", sourceType: " SYSTEM ", sourceSubtype: "x", data: {} } as ActivityItem))
      .toBe("Unknown system event");
    expect(activityStatusLabel(item("message", { role: "user", status: "incomplete", text: "x" }))).toBe("Incomplete");
    expect(activityStatusLabel({ seq: 1, kind: "error", data: { text: "x" } } as ActivityItem)).toBeNull();
  });

  it("previews background failure status beside the detail and keeps unknown endings distinct", () => {
    expect(activityPreview(item("backgroundTask", { taskId: "bg", status: "running", description: "Build", reportedStatus: "failed" })))
      .toBe("Build · failed");
    expect(activityPreview(item("backgroundTask", { taskId: "bg", status: "running", reportedStatus: "killed" })))
      .toBe("Reported killed");
    expect(activityPreview(item("backgroundTask", { taskId: "bg", status: "incomplete" }))).toBeNull();
    expect(activityPreview(item("lifecycle", { scope: "turn", phase: "end", stopReason: "max" })))
      .toBe("turn end · max");
    expect(activityPreview({ seq: 1, kind: "omitted", data: { omittedBytes: 12 } } as ActivityItem))
      .toBe("Content omitted: 12 bytes");
  });

  it("searches typed fields case-insensitively and returns true for an empty query", () => {
    const notification = { seq: 1, kind: "notification", data: { text: "Review READY", provider: "p", identifier: "id-9" } } as ActivityItem;
    expect(matchesSearch(notification, "")).toBe(true);
    expect(matchesSearch(notification, "ready")).toBe(true);
    expect(matchesSearch(notification, "id-9")).toBe(true);
    expect(matchesSearch(notification, "absent")).toBe(false);
  });

  it("bounds reasoning metadata and omits a missing duration", () => {
    expect(reasoningMeta({ status: "running", durationMs: null, estimatedTokens: 3 })).toEqual(["~3 tokens"]);
    expect(reasoningMeta({ status: "running", durationMs: 1200, estimatedTokens: 3 }, { omitDuration: true }))
      .toEqual(["~3 tokens"]);
    expect(reasoningGroupMeta([item("reasoning", { status: "completed", durationMs: 1000 }), item("message", { role: "assistant", status: "completed", text: "x" }, 2)]))
      .toEqual([]);
  });

  it("names a bounded batch of read and shell tools without quoting shell arguments", () => {
    const read = (path: string) => item("toolCall", { name: "Read", status: "completed", input: { path } });
    const shell = (command: string) => item("toolCall", { name: "Bash", status: "completed", input: { command } });
    expect(batchPreview([read("/a/One.ts"), read("/a/Two.ts"), read("/a/Three.ts"), read("/a/Four.ts")], "read"))
      .toBe("One.ts · Two.ts · Three.ts …");
    expect(batchPreview([shell("cargo test --secret-token")], "shell")).toBe("cargo");
    expect(batchPreview([item("message", { role: "assistant", status: "completed", text: "x" })], "shell")).toBe("");
  });
});

describe("archive download filename", () => {
  it("sanitizes segments, falls back to unknown, and formats a UTC stamp", () => {
    expect(archiveDownloadFilename({ id: "task/1", claimedWorkerId: null }, Date.UTC(2026, 0, 2, 3, 4, 5, 678)))
      .toBe("myrlet-unclaimed-task-1-unknown-20260102T030405Z.jsonl");
    expect(archiveDownloadFilename({
      id: "t",
      claimedWorkerId: "w-1",
      executorKind: "codex",
      run: { executorKind: "claude" },
    }, 0)).toBe("myrlet-w-1-t-claude-19700101T000000Z.jsonl");
    expect(archiveDownloadFilename({ id: "t", claimedWorkerId: "  ", executorKind: "pi" }, 0))
      .toBe("myrlet-unknown-t-pi-19700101T000000Z.jsonl");
  });
});
