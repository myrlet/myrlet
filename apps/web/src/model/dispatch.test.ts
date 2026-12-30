// @vitest-environment node

import { describe, expect, it } from "vitest";
import type { RoundSummary, SpaceMessage } from "../api/types";
import { emptyRoundStats, makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import { chatTarget, targetTask, mentions } from "./chatTargets";
import { age, minutes, liveActiveMs, reviewerTags, estimates, median, pressure, resourceLevels, reviewStates, silence, slotMix } from "./dispatch";
import { lineDiff } from "./lineDiff";
import { dependencyPeersOf } from "./taskDependencyHighlight";
import { compactInboxPreview, cardFacts } from "./triage";
import { selectTaskPresentation } from "./taskPresentation";

const sample = makeSnapshot("sample", { status: "finished", rounds: emptyRoundStats({ observed: 1, settled: 1, activeMs: 600000 }) });
const running = makeSnapshot("work", { status: "running", workerOnline: true,
  rounds: emptyRoundStats({ observed: 1, current: 1, knownSteps: 5, completedSteps: 2, activeMs: 240000 }) });
const held = (id: string, ...ids: string[]) => makeSnapshot(id, { status: "held",
  blockedBy: ids.map(taskId => ({ taskId, status: "running", condition: "finished" })) });
const message: SpaceMessage = { id: "msg_1", spaceId: "general", senderKind: "admin", createdAtMs: 5, visibility: "space",
  markdown: "@dev please review", mentions: ["dev"], deliveries: [{target: "dev", outcome: "appended", requestId: "chat_msg_1_work"}], inInbox: false };

describe("dispatch projections", () => {
  it("takes the longest dependency path and counts unique impacted tasks once", () => {
    const tasks = [sample, running, held("a", "work"), held("b", "work"), held("end", "a", "b", "work")];
    const results = estimates(tasks, new Map(), 900000);
    expect(results.get("work")).toMatchObject({ finish: 360000, impact: 3 });
    expect(results.get("end")).toMatchObject({ unlock: 960000, finish: 1560000, hops: 2 });
    expect(dependencyPeersOf("work", tasks).downstream).toEqual(new Set(["a", "b", "end"]));
    expect(dependencyPeersOf("a", tasks).downstream).toEqual(new Set(["end"]));
  });
  it("withholds unknown prerequisites, cyclic estimates and cross-Space baselines", () => {
    const tasks = [sample, held("a", "b"), held("b", "a"), held("c", "missing"), makeSnapshot("queue", { spaceId: "other" })];
    const result = estimates(tasks, new Map(), 5000);
    for (const id of ["a", "b", "c", "queue"]) expect(result.get(id)?.finish).toBeUndefined();
    expect(median([500, 12, 8, 2])).toBe(10);
  });
  it("preserves unclassified occupied slots and never calls an idle claim free", () => {
    const w = makeWorker("w", { activeTasks: 3, inventory: { slots: 4, executors: [], capabilities: [] } });
    expect(slotMix([w], [makeSnapshot("i", { status: "idle", claimedWorkerId: "w" }), { ...running, claimedWorkerId: "w" }]))
      .toMatchObject({ running: 1, idle: 1, other: 1, free: 1 });
    expect(resourceLevels(w).disk).toBeNull();
  });
  it("counts beyond twelve Slots without offering offline or draining capacity as free", () => {
    const large = makeWorker("large", { activeTasks: 2, inventory: { slots: 13, executors: [], capabilities: [] } });
    const workers = [large, makeWorker("gone", { online: false }), makeWorker("drain", { draining: true, activeTasks: 1 })];
    const claims = [
      makeSnapshot("running", { status: "running", claimedWorkerId: "large", slotId: "slot-13" }),
      makeSnapshot("idle", { status: "idle", claimedWorkerId: "drain", slotId: "slot-1" }),
    ];
    const mix = slotMix(workers, claims);
    expect(mix).toMatchObject({ slots: 15, running: 1, idle: 1, other: 1, occupied: 3, free: 11 });
    expect(mix.label).toContain("1 draining");
  });
  it("retains zero disk capacity available and suppresses stale warnings", () => {
    const w = makeWorker("low");
    const latest = { cpu: { usageCores: 1, capacityCores: 4 }, memory: { usedBytes: 0, capacityBytes: 32 },
      disk: { availableBytes: 0, totalBytes: 100 } } as NonNullable<typeof w.metrics.latest>;
    expect(resourceLevels({ ...w, metrics: { freshness: "fresh", latest } })).toEqual({ CPU: 25, RAM: 0, disk: 0, low: true });
    expect(resourceLevels({ ...w, metrics: { freshness: "stale", latest } }).low).toBe(false);
  });
  it("uses the last actual Activity timestamp, with strict 3m and 10m boundaries", () => {
    const obs = { last: { time: 1000, label: "Read" } };
    expect(silence(obs, 181000)?.tone).toBe("active");
    expect(silence(obs, 181001)?.tone).toBe("quiet");
    expect(silence(obs, 601001)?.tone).toBe("stalled?");
    expect(silence(undefined, 900000)).toBeUndefined();
    expect(silence(obs, 100)).toBeUndefined();
    const rounds = [500, 1200].map(n => ({ usage: { cacheReadTokens: n } }) as RoundSummary);
    expect(pressure(rounds)).toBe(true);
  });
  it("resolves real Task Definition handles only from current details", () => {
    const record = makeTaskRecord("work", { task: { handle: "live" }, updatedAtMs: 2 });
    const factsById = new Map([["work", cardFacts(record)]]);
    expect(selectTaskPresentation(running, { factsById }).handle).toBe("live");
    expect(selectTaskPresentation({ ...running, updatedAtMs: 3 }, { factsById }).handle).toBeNull();
    expect(selectTaskPresentation({ ...running, handle: "served" }, { factsById }).handle).toBe("served");
  });
  it("hides internal delivery ids and compacts links before clipping Inbox previews", () => {
    expect(chatTarget(message, "task:work", [{ ...running, handle: "dev" }]).label).toBe("@dev");
    expect(chatTarget(message, "task:unknown", [running]).label).toBe("Task");
    expect(compactInboxPreview("https://github.com/a/b/pull/42 and https://github.com/a/b/issues/99")).toBe("PR #42 and Issue #99");
  });
  it("keeps routed mentions bound to their original Task and Space", () => {
    const reused = makeSnapshot("recent", { handle: "dev", createdAtMs: 10 });
    expect(targetTask(message, "dev", [reused, running])?.id).toBe("work");
    expect(targetTask(message, "dev", [reused, { ...running, spaceId: "elsewhere" }])).toBeUndefined();
    expect(targetTask({ ...message, deliveries: [] }, "dev", [reused])).toBeUndefined();
    expect("a@b.io @x.net @dev @task:abc".match(mentions)).toEqual(["@dev", "@task:abc"]);
  });
  it("recognizes mention-prefixed review markers and deduplicates repeated URLs per repository", () => {
    const url = "https://github.com/org/one/pull/420";
    const rows = ["review-requested", "changes-requested", "review-requested", "changes-requested", "review-requested", "changes-requested"]
      .map((tag, i) => ({ ...message, id: `msg_${i}`, markdown: `@review [${tag}] ${url} ${url}` }));
    const state = reviewStates(rows, new Map());
    expect(state.get("org/one/pull/420")?.label).toBe("R3 cap");
    expect(state.has("org/other/pull/420")).toBe(false);
  });
  it("compares prior to current by line and bounds large replacements", () => {
    expect(lineDiff("a\nb\nc", "a\nd\nc").map(l => l.kind)).toEqual(["same", "removed", "added", "same"]);
    expect(lineDiff("a\n".repeat(4000), "b\n".repeat(4000))).toHaveLength(8001);
  });
});

it("uses hours for long waits and recognizes actual reviewer tags, not handle substrings", () => {
  expect(age(59999)).toBe("59s");
  expect(age(3600000)).toBe("1h 0m");
  expect(age(987 * 60000)).toBe("16h 27m");
  expect(reviewerTags(["review", "role:pr-review-chatgpt"])).toBe(true);
  expect(reviewerTags(["role:reviewer"])).toBe(true);
  expect(reviewerTags(["role:preview", "role:dev"])).toBe(false);
});

it("does not move a merge to a later visit or regress it on a delayed review", () => {
  const rows = ["merged", "merged", "approved"].map((tag, i) => ({ ...message, createdAtMs: i + 1,
    markdown: `@owner [${tag}] https://github.com/Org/One/pull/123` }));
  const state = reviewStates(rows, new Map());
  expect(state.get("org/one/pull/123")).toMatchObject({ label: "merged", mergedAtMs: 1 });
});

it("adds only the matching open round to the measured active time", () => {
  const last = { taskId: running.id, number: 1, startedAtMs: 100, endedAtMs: null } as RoundSummary;
  const measured = running.rounds.activeMs;
  expect(liveActiveMs(running, { rounds: [last] }, 200)).toBe(measured + 100);
  expect(liveActiveMs(running, { rounds: [{ ...last, endedAtMs: 160 }] }, 200)).toBe(measured);
  expect(liveActiveMs(running, { rounds: [{ ...last, number: 2 }] }, 200)).toBe(measured);
  expect(liveActiveMs({ ...running, workerOnline: false }, { rounds: [last] }, 200)).toBe(measured);
});

it("shortens estimated hours and full commit hashes without shortening issue numbers", () => {
  expect(minutes(90 * 60000)).toBe("1.5h");
  expect(minutes(216 * 60000)).toBe("3.6h");
  expect(compactInboxPreview(`PR #461 head ${"5b6ee55" + "a".repeat(33)}`)).toBe("PR #461 head 5b6ee55");
});
