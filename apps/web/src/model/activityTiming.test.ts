import { expect, it } from "vitest";
import type { RoundSummary } from "../api/types";
import { makeTaskRecord } from "../test/fixtures";
import { activityTiming } from "./activityTiming";

it("uses measured spans only and never infers model time from a gap", () => {
  const task = makeTaskRecord("t", { createdAtMs: 1, claimedAtMs: 21 });
  const base = { taskId: "t", requestId: null, usage: null, knownSteps: 0, completedSteps: 0, hasResult: false };
  const rounds: RoundSummary[] = [
    { ...base, number: 1, startedAtMs: 21, endedAtMs: 40, reason: "idle" },
    { ...base, number: 2, startedAtMs: 60, endedAtMs: null, reason: null },
  ];
  const report = activityTiming(task, rounds, [
    { seq: 1, kind: "toolCall", data: { name: "bash", status: "completed", durationMs: 12 } },
    { seq: 2, kind: "toolCall", data: { name: "read", status: "running" } },
  ], 100);
  expect(report.spans.map(s => s.ms)).toEqual([20, null, 12, 20]);
  expect(report.calls).toHaveLength(1);
  expect(activityTiming(task, [rounds[0], { ...rounds[1], number: 3 }], [], 100).spans[3].ms).toBeNull();
});
