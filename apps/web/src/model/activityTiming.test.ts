// @vitest-environment node

import { expect, it } from "vitest";
import type { RoundSummary } from "../api/types";
import { emptyRoundStats, makeTaskRecord } from "../test/fixtures";
import { activityDurationMs, activityDurationReferences, taskTiming } from "./activityTiming";

it("uses measured spans only and never infers model time from a gap", () => {
  const task = makeTaskRecord("t", { createdAtMs: 1, claimedAtMs: 21, rounds: emptyRoundStats({ observed: 2 }) });
  const base = { taskId: "t", requestId: null, usage: null, knownSteps: 0, completedSteps: 0, hasResult: false };
  const rounds: RoundSummary[] = [
    { ...base, number: 1, startedAtMs: 21, endedAtMs: 40, reason: "idle" },
    { ...base, number: 2, startedAtMs: 60, endedAtMs: null, reason: null },
  ];
  expect(taskTiming(task, rounds, 100)).toEqual({ queue: 20, tools: null, wait: 20 });
  const timed = rounds.map(r => ({ ...r, toolDurationMs: 12 }));
  expect(taskTiming(task, timed, 100).tools).toBe(24);
  expect(taskTiming(task, timed.slice(0, 1), 100).tools).toBeNull();
  expect(taskTiming(task, [rounds[0], { ...rounds[1], number: 3 }], 100).wait).toBeNull();
});

it("shares reported-duration references per Round without inventing an end for an open Round", () => {
  const base = { taskId: "t", requestId: null, usage: null, knownSteps: 0, completedSteps: 0, hasResult: false };
  const rounds: RoundSummary[] = [
    { ...base, number: 1, startedAtMs: 21, endedAtMs: 1021, reason: "idle" },
    { ...base, number: 2, startedAtMs: 1100, endedAtMs: null, reason: null },
  ];
  const items = [
    { seq: 1, kind: "toolCall" as const, roundNumber: 1, data: { name: "Bash", status: "completed" as const, durationMs: 25 } },
    { seq: 2, kind: "reasoning" as const, roundNumber: 1, data: { status: "completed" as const, durationMs: 75 } },
    { seq: 3, kind: "toolCall" as const, roundNumber: 2, data: { name: "Bash", status: "completed" as const, durationMs: 30 } },
    { seq: 4, kind: "toolCall" as const, roundNumber: 2, data: { name: "Read", status: "running" as const, durationMs: null } },
    { seq: 5, kind: "toolCall" as const, data: { name: "Read", status: "completed" as const, durationMs: -1 } },
  ];
  expect(items.map(activityDurationMs)).toEqual([25, 75, 30, null, null]);
  const references = activityDurationReferences(items, rounds);
  expect(references.get(1)).toBe(1000);
  expect(references.get(2)).toBe(1000);
  expect(references.get(3)).toBe(30);
  expect(references.has(4)).toBe(false);
  expect(references.has(5)).toBe(false);
});
