import { waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import type { RoundDetail } from "../api/types";
import { deferred, emptyRoundStats, makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { createCardFactReads, type CardRoundsMap } from "./cardFactReads";

function running(current: number) {
  return makeSnapshot("run", {
    status: "running", updatedAtMs: current, claimedWorkerId: "worker", workerOnline: true,
    rounds: emptyRoundStats({ current, observed: current, knownSteps: 6, completedSteps: 4 }),
  });
}

function detail(number: number): RoundDetail {
  return {
    number, taskId: "run", startedAtMs: 1, endedAtMs: null, reason: null, requestId: null,
    usage: null, result: null, hasResult: false, knownSteps: 2, completedSteps: 0,
    progress: [
      { index: 1, title: "Pending", status: "pending", estimateMin: 1 },
      { index: 4, title: "Verify", status: "running", estimateMin: 1, detail: "Long note" },
    ],
  };
}

it("never stamps old card facts or a late same-Round plan with a newer Snapshot version", async () => {
  vi.useFakeTimers();
  const old = deferred<RoundDetail>();
  const getTaskRound = vi.fn<HubClient["getTaskRound"]>().mockResolvedValueOnce(detail(2))
    .mockReturnValueOnce(old.promise).mockResolvedValue({ ...detail(2), completedSteps: 2 });
  const getTask = vi.fn().mockResolvedValueOnce({ task: makeTaskRecord("run", { updatedAtMs: 2 }) })
    .mockResolvedValue({ task: makeTaskRecord("run", { updatedAtMs: 4 }) });
  const publish = vi.fn();
  const reads = createCardFactReads({ getTaskRound, getTask } as unknown as HubClient, publish);
  const update = (updatedAtMs: number) =>
    reads.update([{ ...running(2), updatedAtMs }], new Set(["run"]), undefined, null, []);
  try {
    update(2);
    await vi.advanceTimersByTimeAsync(20);
    update(3);
    update(4);
    old.resolve({ ...detail(2), completedSteps: 1 });
    await vi.advanceTimersByTimeAsync(20);
    const [facts, rounds] = publish.mock.calls.at(-1)!;
    expect(rounds.get("run")).toMatchObject({ updatedAtMs: 4, completedSteps: 2 });
    expect(facts.get("run")?.updatedAtMs).toBe(4);
  } finally {
    reads.dispose();
    vi.useRealTimers();
  }
});

it("loads only the visible current Round, ignores a late reply and retains only card facts", async () => {
  let resolve!: (value: RoundDetail) => void;
  const getTaskRound = vi.fn<HubClient["getTaskRound"]>()
    .mockReturnValueOnce(new Promise(done => { resolve = done; }))
    .mockResolvedValueOnce(detail(3));
  let rounds: CardRoundsMap = new Map();
  const reads = createCardFactReads({ getTaskRound } as unknown as HubClient, (_, next) => { rounds = next; });
  const visible = new Set(["run"]);
  try {
    reads.update([running(2)], new Set(), undefined, null, []);
    expect(getTaskRound).not.toHaveBeenCalled();
    reads.update([running(2)], visible, undefined, null, []);
    reads.update([running(3)], visible, undefined, null, []);
    resolve(detail(2));
    await waitFor(() => expect(rounds.get("run")).toEqual({
      steps: [
        { index: 1, title: "Pending", status: "pending", estimateMin: 1 },
        { index: 4, title: "Verify", status: "running", estimateMin: 1, detail: "Long note" },
      ],
      weighted: { ratio: 0, segments: [{ status: "pending", estimateMin: 1 }, { status: "running", estimateMin: 1 }] },
      startedAtMs: 1, settled: null, timing: { status: "running", estimateMin: 1 }, recent: null,
      number: 3, updatedAtMs: 3, knownSteps: 2, completedSteps: 0, focus: "Verify", note: "Long note", additional: 0,
      remaining: [{ index: 1, title: "Pending", status: "pending", estimateMin: 1 }],
    }));
    reads.update([running(3)], visible, undefined, null, []);
    expect(getTaskRound).toHaveBeenCalledTimes(2);
    expect(getTaskRound).toHaveBeenLastCalledWith("run", 3, expect.any(AbortSignal));
    reads.update([], new Set(), undefined, null, []);
    await waitFor(() => expect(rounds.size).toBe(0));
  } finally {
    reads.dispose();
  }
});

it("cancels the Round read when the card leaves the viewport", () => {
  const getTaskRound = vi.fn<HubClient["getTaskRound"]>().mockResolvedValue(detail(2));
  const reads = createCardFactReads({ getTaskRound } as unknown as HubClient, vi.fn());
  reads.update([running(2)], new Set(["run"]), undefined, null, []);
  reads.update([running(2)], new Set(), undefined, null, []);
  expect(getTaskRound.mock.calls[0][2]?.aborted).toBe(true);
  reads.dispose();
});

it("shares one Round read with the reader, then drops it on Idle and rejects an ended Round", async () => {
  const getTaskRound = vi.fn<HubClient["getTaskRound"]>()
    .mockResolvedValueOnce(detail(2))
    .mockResolvedValueOnce({ ...detail(3), endedAtMs: 9, reason: "idle" });
  const getTask = vi.fn();
  let plans: CardRoundsMap = new Map();
  const reads = createCardFactReads({ getTaskRound, getTask } as unknown as HubClient, (_, next) => { plans = next; });
  try {
    reads.update([running(2)], new Set(["run"]), undefined, null, []);
    const task = makeTaskRecord("run", { status: "running", updatedAtMs: 2, rounds: running(2).rounds });
    reads.update([], new Set(), "run", task, []);
    await waitFor(() => expect(plans.get("run")?.focus).toBe("Verify"));
    expect(getTaskRound).toHaveBeenCalledTimes(1);
    reads.update([], new Set(), "run", { ...task, status: "idle", updatedAtMs: 3 }, []);
    await waitFor(() => expect(plans.size).toBe(0));
    reads.update([running(3)], new Set(), "run", null, []);
    await vi.waitFor(() => expect(getTaskRound).toHaveBeenCalledTimes(2));
    await new Promise(resolve => requestAnimationFrame(resolve));
    expect(plans.size).toBe(0);
    expect(getTask).not.toHaveBeenCalled();
  } finally {
    reads.dispose();
  }
});

it("keeps progress independent and drops a removed registration even when its URL remains in the Result", async () => {
  const getTaskRound = vi.fn().mockResolvedValue(detail(2));
  const task = makeTaskRecord("run", {
    status: "running", updatedAtMs: 2, rounds: running(2).rounds,
    deliverable: { links: [{ id: "pr", url: "https://github.com/org/project/pull/42", title: null }], artifacts: [], result: {
      markdown: "https://github.com/org/project/pull/42", sha256: "a".repeat(64), recordedAtMs: 2,
    } },
  });
  let finish!: () => void;
  const getTask = vi.fn().mockReturnValueOnce(new Promise(resolve => { finish = () => resolve({ task }); }));
  let links: string[] = [];
  let step: string | null | undefined;
  const reads = createCardFactReads({ getTaskRound, getTask } as unknown as HubClient, (facts, plans) => {
    step = plans.get("run")?.focus;
    links = facts.get("run")?.links.map(link => link.shortLabel) ?? [];
  });
  try {
    const visible = new Set(["run"]);
    reads.update([running(2)], visible, undefined, null, []);
    await waitFor(() => expect(step).toBe("Verify"));
    reads.update([running(2)], visible, undefined, null, []);
    finish();
    await waitFor(() => expect(links).toEqual(["PR #42"]));
    expect(getTask).toHaveBeenCalledTimes(1);
    expect(getTaskRound).toHaveBeenCalledTimes(1);
    reads.update([running(2)], visible, "run", { ...task, updatedAtMs: 3, deliverable: {
      ...task.deliverable, links: [],
    } }, []);
    await waitFor(() => expect(links).toEqual([]));
  } finally {
    reads.dispose();
  }
});

it("refreshes visible links at an unchanged timestamp and fences invalidated replies", async () => {
  const snapshot = makeSnapshot("same", { status: "idle", updatedAtMs: 1 });
  const record = (n: number) => ({ task: makeTaskRecord("same", {
    status: "idle", updatedAtMs: 1,
    deliverable: { result: null, artifacts: [], links: [{ id: "pr", title: null, url: `https://github.com/a/b/pull/${n}` }] },
  }) });
  let respond!: () => void;
  const getTask = vi.fn().mockResolvedValueOnce(record(1))
    .mockReturnValueOnce(new Promise(resolve => { respond = () => resolve(record(2)); }))
    .mockResolvedValueOnce(record(3));
  const seen: string[] = [];
  const reads = createCardFactReads({ getTask } as unknown as HubClient, facts => {
    seen.push(facts.get("same")!.links[0].shortLabel);
  });
  const render = (visible: boolean) => reads.update([snapshot], new Set(visible ? ["same"] : []), undefined, null, []);
  try {
    render(true);
    await waitFor(() => expect(seen).toEqual(["PR #1"]));
    reads.invalidate("same");
    render(false);
    expect(getTask).toHaveBeenCalledTimes(1);
    render(true);
    reads.invalidate("same");
    render(true);
    respond();
    await waitFor(() => expect(seen).toEqual(["PR #1", "PR #3"]));
    render(true);
    expect(getTask).toHaveBeenCalledTimes(3);
  } finally {
    reads.dispose();
  }
});

it("does not read settled replies to find unregistered PR links", async () => {
  const rounds = emptyRoundStats({ observed: 1, settled: 1 });
  const task = makeTaskRecord("run", { status: "idle", rounds, updatedAtMs: 1 });
  const getTask = vi.fn().mockResolvedValue({ task });
  const getTaskRound = vi.fn();
  const seen = vi.fn();
  const reads = createCardFactReads({ getTask, getTaskRound } as unknown as HubClient, facts => seen(facts.get("run")?.links));
  try {
    reads.update([makeSnapshot("run", { status: "idle", rounds, updatedAtMs: 1 })], new Set(["run"]), undefined, null, []);
    await waitFor(() => expect(seen).toHaveBeenCalledWith([]));
    expect(getTaskRound).not.toHaveBeenCalled();
  } finally {
    reads.dispose();
  }
});

it("requests only the latest settled round on a visible expanded Idle card and drops it on resume", async () => {
  const stats = emptyRoundStats({ current: null, observed: 9, settled: 9 });
  const task = makeSnapshot("run", { status: "idle", rounds: stats, updatedAtMs: 9 });
  const getTaskRound = vi.fn<HubClient["getTaskRound"]>().mockResolvedValueOnce({
    ...detail(9), hasResult: true, result: "Report ".repeat(1000), endedAtMs: 9000, reason: "idle",
  }).mockResolvedValueOnce(detail(10));
  const getTask = vi.fn().mockResolvedValue({ task: makeTaskRecord("run", { status: "idle", rounds: stats, updatedAtMs: 9 }) });
  let plans: CardRoundsMap = new Map();
  const reads = createCardFactReads({ getTask, getTaskRound } as unknown as HubClient, (_, next) => { plans = next; });
  const visible = new Set([task.id]);
  try {
    reads.update([task], visible, undefined, null, []);
    await waitFor(() => expect(getTask).toHaveBeenCalledTimes(1));
    expect(getTaskRound).not.toHaveBeenCalled();
    reads.update([task], visible, undefined, null, [], visible);
    await waitFor(() => expect(plans.get(task.id)?.settled?.result).toHaveLength(320));
    expect(getTaskRound).toHaveBeenCalledWith(task.id, 9, expect.any(AbortSignal));
    reads.update([task], visible, undefined, null, [], visible);
    expect(getTaskRound).toHaveBeenCalledTimes(1);
    reads.update([running(10)], visible, undefined, null, [], visible);
    await waitFor(() => expect(plans.get(task.id)?.number).toBe(10));
    expect(plans.get(task.id)?.settled).toBeNull();
  } finally {
    reads.dispose();
  }
});

it("rejects a late settled reply even when the next snapshot shares its timestamp", async () => {
  let resolve!: (value: RoundDetail) => void;
  const getTaskRound = vi.fn<HubClient["getTaskRound"]>()
    .mockReturnValueOnce(new Promise(done => { resolve = done; }))
    .mockResolvedValueOnce(detail(3));
  const task = makeSnapshot("run", { status: "idle", updatedAtMs: 3,
    rounds: emptyRoundStats({ observed: 2, settled: 2, current: null }) });
  const seen: number[] = [];
  const reads = createCardFactReads({ getTaskRound } as unknown as HubClient, (_, plans) => {
    const plan = plans.get("run");
    if (plan) seen.push(plan.number);
  });
  const visible = new Set([task.id]);
  try {
    reads.update([task], visible, undefined, null, [], visible);
    reads.update([running(3)], visible, undefined, null, [], visible);
    resolve({ ...detail(2), endedAtMs: 9, reason: "idle", result: "Old reply", hasResult: true });
    await waitFor(() => expect(seen).toContain(3));
    expect(seen).not.toContain(2);
  } finally {
    reads.dispose();
  }
});

it("publishes selected card facts only when their contents change, even at the same timestamp", async () => {
  const publish = vi.fn();
  const reads = createCardFactReads({} as HubClient, publish);
  const task = makeTaskRecord("t", { updatedAtMs: 2 });
  const update = async (record: typeof task) => {
    reads.update([], new Set(), "t", record, []);
    await new Promise(resolve => requestAnimationFrame(resolve));
  };
  try {
    await update(task);
    await update(structuredClone(task));
    expect(publish).toHaveBeenCalledOnce();
    await update({ ...task, deliverable: { ...task.deliverable,
      links: [{ id: "pr", title: null, url: "https://github.com/example/project/pull/29" }] } });
    expect(publish).toHaveBeenCalledTimes(2);
    expect(publish.mock.calls[1][0].get("t").links[0].shortLabel).toBe("PR #29");
  } finally {
    reads.dispose();
  }
});
