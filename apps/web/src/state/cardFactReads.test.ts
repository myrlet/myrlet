import { waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import type { RoundDetail } from "../api/types";
import { emptyRoundStats, makeSnapshot, makeTaskRecord } from "../test/fixtures";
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
    reads.update([], new Set(), "run", { ...task, kind: "execution", status: "idle", updatedAtMs: 3 }, []);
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

it("keeps running progress visible while reading PRs and drops links when the Result is replaced", async () => {
  const getTaskRound = vi.fn().mockResolvedValue(detail(2));
  const task = makeTaskRecord("run", {
    status: "running", updatedAtMs: 2, rounds: running(2).rounds,
    deliverable: { links: [], artifacts: [], result: {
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
      ...task.deliverable, result: { markdown: "New report", sha256: "b".repeat(64), recordedAtMs: 3 },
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

it("shows only linked PR mentions from the latest settled reply when Task output is absent", async () => {
  const rounds = emptyRoundStats({ observed: 3, settled: 3 });
  const snapshot = makeSnapshot("run", { status: "idle", updatedAtMs: 3, rounds });
  const task = makeTaskRecord("run", { status: "idle", updatedAtMs: 3, rounds });
  const getTask = vi.fn().mockResolvedValue({ task });
  const getTaskRound = vi.fn().mockResolvedValue({ ...detail(3), endedAtMs: 8, hasResult: true,
    result: "[Patch](https://github.com/a/b/pull/323) https://github.com/a/b/pull/323#notes " +
      "`https://github.com/a/b/pull/99` https://github.com/a/b/issues/2" });
  const visible = new Set(["run"]);
  const seen = vi.fn();
  const reads = createCardFactReads({ getTask, getTaskRound } as unknown as HubClient, facts => seen(facts.get("run")));
  try {
    reads.update([snapshot], visible, undefined, null, []);
    await waitFor(() => expect(seen).toHaveBeenLastCalledWith(expect.objectContaining({
      resultExcerpt: "", links: [expect.objectContaining({ shortLabel: "PR #323", mentionedInRound: 3 })],
    })));
    reads.update([snapshot], visible, "run", task, []);
    reads.update([snapshot], visible, undefined, null, []);
    expect(getTaskRound).toHaveBeenCalledExactlyOnceWith("run", 3, expect.any(AbortSignal));
    reads.update([snapshot], visible, "run", { ...task, deliverable: { ...task.deliverable,
      links: [{ id: "link", url: "https://github.com/a/b/pull/324", title: null }] } }, []);
    await waitFor(() => expect(seen.mock.lastCall?.[0].links).toMatchObject([{ shortLabel: "PR #324" }]));
    expect(getTaskRound).toHaveBeenCalledTimes(1);
  } finally {
    reads.dispose();
  }
});
