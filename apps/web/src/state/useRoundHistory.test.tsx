/**
 * Round history reads: ascending pages, Load more continuation, a fresh head on
 * a derived-stats change, and session fencing. Round detail is fenced to the
 * selection, the Round number, and the session client.
 */

import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import type { RoundDetail, RoundPage } from "../api/types";
import { deferred } from "../test/fixtures";
import { readCachedTaskRound } from "./taskEntityCache";
import { mergeRoundPages, useRoundDetail, useRoundHistory } from "./useRoundHistory";

afterEach(cleanup);

function summary(number: number): RoundPage["rounds"][number] {
  return {
    number,
    taskId: "t1",
    startedAtMs: number * 1_000,
    endedAtMs: number * 1_000 + 500,
    reason: "idle",
    requestId: null,
    usage: null,
    completedSteps: 1,
    knownSteps: 1,
    hasResult: true,
  };
}

function page(numbers: readonly number[], nextAfter: number | null = null): RoundPage {
  return { rounds: numbers.map(summary), nextAfter };
}

/** Widen a fake with only the reads the hook performs. */
function clientWith(reads: Pick<HubClient, "getTaskRounds">): HubClient {
  return reads as HubClient;
}

describe("mergeRoundPages", () => {
  it("keeps one summary per Round, sorted ascending", () => {
    const merged = mergeRoundPages([summary(1), summary(2)], [summary(2), summary(3)]);
    expect(merged.map((round) => round.number)).toEqual([1, 2, 3]);
  });
});

describe("useRoundHistory", () => {
  it("reads the first page on mount and follows nextAfter for Load more", async () => {
    const getTaskRounds = vi
      .fn()
      .mockResolvedValueOnce(page([1, 2], 2))
      .mockResolvedValueOnce(page([3, 4], null));
    const clientRef = { current: clientWith({ getTaskRounds }) };
    const { result } = renderHook(() => useRoundHistory({ taskId: "t1", clientRef, revision: 0 }));

    await waitFor(() => expect(result.current.rounds.map((round) => round.number)).toEqual([1, 2]));
    expect(result.current.hasMore).toBe(true);
    await act(async () => {
      await result.current.loadMore();
    });
    expect(result.current.rounds.map((round) => round.number)).toEqual([1, 2, 3, 4]);
    expect(result.current.hasMore).toBe(false);
    expect(getTaskRounds).toHaveBeenNthCalledWith(2, "t1", 2, 20, expect.anything());
  });

  it("re-reads the head when the derived Round stats change", async () => {
    const getTaskRounds = vi
      .fn()
      .mockResolvedValueOnce(page([1], null))
      .mockResolvedValueOnce(page([1, 2], null));
    const clientRef = { current: clientWith({ getTaskRounds }) };
    const { result, rerender } = renderHook(
      ({ revision }) => useRoundHistory({ taskId: "t1", clientRef, revision }),
      { initialProps: { revision: 0 } },
    );
    await waitFor(() => expect(result.current.rounds).toHaveLength(1));
    rerender({ revision: 1 });
    await waitFor(() => expect(result.current.rounds.map((round) => round.number)).toEqual([1, 2]));
  });

  it("keeps already loaded pages when a new Round begins or settles", async () => {
    const getTaskRounds = vi
      .fn()
      .mockResolvedValueOnce(page([1, 2], 2))
      .mockResolvedValueOnce(page([3, 4], 4))
      .mockResolvedValueOnce(page([1, 5], 1));
    const clientRef = { current: clientWith({ getTaskRounds }) };
    const { result, rerender } = renderHook(
      ({ revision }) => useRoundHistory({ taskId: "t1", clientRef, revision }),
      { initialProps: { revision: 0 } },
    );
    await waitFor(() => expect(result.current.rounds.map((round) => round.number)).toEqual([1, 2]));
    await act(async () => {
      await result.current.loadMore();
    });
    expect(result.current.rounds.map((round) => round.number)).toEqual([1, 2, 3, 4]);

    // A begin or settle refreshes the head; the pages already read stay, and the cursor
    // remains past them so no history disappears or is re-fetched.
    rerender({ revision: 1 });
    await waitFor(() =>
      expect(result.current.rounds.map((round) => round.number)).toEqual([1, 2, 3, 4, 5]),
    );
    expect(result.current.hasMore).toBe(true);
    await act(async () => {
      await result.current.loadMore();
    });
    expect(getTaskRounds).toHaveBeenNthCalledWith(4, "t1", 4, 20, expect.anything());
  });

  it("finishes a continuation before coalescing live revisions into one refresh", async () => {
    let finish!: (value: RoundPage) => void;
    const continuation = new Promise<RoundPage>(resolve => { finish = resolve; });
    const getTaskRounds = vi.fn()
      .mockResolvedValueOnce(page([1], 1))
      .mockReturnValueOnce(continuation)
      .mockResolvedValueOnce(page([1], 1))
      .mockResolvedValueOnce(page([3]));
    const clientRef = { current: clientWith({ getTaskRounds }) };
    const { result, rerender } = renderHook(
      ({ revision }) => useRoundHistory({ taskId: "t1", clientRef, revision }),
      { initialProps: { revision: 0 } },
    );
    await waitFor(() => expect(result.current.hasMore).toBe(true));
    act(() => { void result.current.loadMore(); });
    rerender({ revision: 1 });
    rerender({ revision: 2 });
    expect(getTaskRounds).toHaveBeenCalledTimes(2);
    expect(getTaskRounds.mock.calls[1][3].aborted).toBe(false);
    await act(async () => { finish(page([2], 2)); });
    await waitFor(() => expect(result.current.loading).toBe(false));
    await act(() => result.current.loadMore());
    expect(getTaskRounds.mock.calls.map(call => call[1])).toEqual([null, 1, null, 2]);
    expect(result.current.rounds.map(round => round.number)).toEqual([1, 2, 3]);
  });

  it("uses the fresh cursor when the previous history was complete", async () => {
    const getTaskRounds = vi
      .fn()
      .mockResolvedValueOnce(page([1, 2], null))
      .mockResolvedValueOnce(page([1, 2, 3], null));
    const clientRef = { current: clientWith({ getTaskRounds }) };
    const { result, rerender } = renderHook(
      ({ revision }) => useRoundHistory({ taskId: "t1", clientRef, revision }),
      { initialProps: { revision: 0 } },
    );
    await waitFor(() => expect(result.current.rounds).toHaveLength(2));
    rerender({ revision: 1 });
    await waitFor(() =>
      expect(result.current.rounds.map((round) => round.number)).toEqual([1, 2, 3]),
    );
    expect(result.current.hasMore).toBe(false);
  });

  it("updates the open Round past the first page when it settles", async () => {
    const first = Array.from({ length: 20 }, (_, index) => index + 1);
    const getTaskRounds = vi.fn()
      .mockResolvedValueOnce(page(first, 20))
      .mockResolvedValueOnce({ rounds: [{ ...summary(21), reason: null, endedAtMs: null }], nextAfter: null })
      .mockResolvedValueOnce(page([21, 22]));
    const clientRef = { current: clientWith({ getTaskRounds }) };
    const { result, rerender } = renderHook(
      ({ revision }) => useRoundHistory({ taskId: "t1", clientRef, revision }),
      { initialProps: { revision: 0 } },
    );
    await waitFor(() => expect(result.current.rounds).toHaveLength(20));
    await act(() => result.current.loadMore());
    expect(result.current.rounds.at(-1)?.endedAtMs).toBeNull();
    rerender({ revision: 1 });
    await waitFor(() => expect(result.current.rounds).toHaveLength(22));
    expect(getTaskRounds).toHaveBeenLastCalledWith("t1", 20, 20, expect.anything());
    expect(result.current.rounds[20].reason).toBe("idle");
    expect(result.current.hasMore).toBe(false);
  });

  it("never commits a page read on a replaced session client", async () => {
    const first = clientWith({ getTaskRounds: vi.fn(async () => page([1], null)) });
    const clientRef = { current: first };
    const { result, rerender } = renderHook(() => useRoundHistory({ taskId: "t1", clientRef, revision: 0 }));
    await waitFor(() => expect(result.current.rounds).toHaveLength(1));

    clientRef.current = clientWith({ getTaskRounds: vi.fn(async () => page([9], null)) });
    rerender();
    // The previous session's range never renders under the new client.
    expect(result.current.rounds).toEqual([]);
    await waitFor(() => expect(result.current.rounds.map((round) => round.number)).toEqual([9]));
  });

  it("reports an absent Task as no read", async () => {
    const getTaskRounds = vi.fn();
    const clientRef = { current: clientWith({ getTaskRounds }) };
    const { result } = renderHook(() => useRoundHistory({ taskId: null, clientRef, revision: 0 }));
    expect(result.current.rounds).toEqual([]);
    expect(result.current.awaitingFirstPage).toBe(false);
    expect(getTaskRounds).not.toHaveBeenCalled();
  });
});

describe("useRoundDetail", () => {
  function detail(number: number): RoundDetail {
    return { ...summary(number), progress: null, result: `Round ${number}` };
  }

  it("shares a revision until its last reader leaves and fences a late transport completion", async () => {
    const old = deferred<RoundDetail>();
    const getTaskRound = vi.fn<HubClient["getTaskRound"]>().mockReturnValueOnce(old.promise)
      .mockResolvedValueOnce(detail(1));
    const client = { getTaskRound } as unknown as HubClient;
    const card = new AbortController();
    const reader = new AbortController();
    const read = (controller: AbortController) => readCachedTaskRound(client, "t1", 1, controller.signal, 1);
    const a = read(card);
    const b = read(reader);
    expect(getTaskRound).toHaveBeenCalledTimes(1);
    card.abort();
    await expect(a).rejects.toMatchObject({ name: "AbortError" });
    expect(getTaskRound.mock.calls[0][2]?.aborted).toBe(false);
    reader.abort();
    await expect(b).rejects.toMatchObject({ name: "AbortError" });
    expect(getTaskRound.mock.calls[0][2]?.aborted).toBe(true);
    await read(new AbortController());
    old.resolve({ ...detail(1), result: "stale" });
    await old.promise;
    expect((await read(new AbortController())).result).toBe("Round 1");
    expect(getTaskRound).toHaveBeenCalledTimes(2);
  });

  it("does not pin an open Round to the settled revision inside the cache TTL", async () => {
    const getTaskRound = vi.fn<HubClient["getTaskRound"]>()
      .mockResolvedValueOnce({ ...detail(1), endedAtMs: null, reason: null, hasResult: false, result: null })
      .mockResolvedValueOnce(detail(1));
    const clientRef = { current: { getTaskRound } as unknown as HubClient };
    const { result, rerender } = renderHook((revision: number) =>
      useRoundDetail({ taskId: "t1", number: 1, clientRef, revision }), { initialProps: 1 });
    await act(async () => {});
    expect(result.current.detail?.endedAtMs).toBeNull();
    await act(async () => rerender(2));
    expect(result.current.detail?.result).toBe("Round 1");
  });

  it("reads one Round and fences a response to the selected number", async () => {
    const getTaskRound = vi.fn(async (_task: string, number: number) => detail(number));
    const clientRef = { current: { getTaskRound } as unknown as HubClient };
    const { result, rerender } = renderHook(
      ({ number }) => useRoundDetail({ taskId: "t1", number, clientRef }),
      { initialProps: { number: 1 as number | null } },
    );
    await waitFor(() => expect(result.current.detail?.number).toBe(1));
    rerender({ number: 2 });
    await waitFor(() => expect(result.current.detail?.number).toBe(2));
    expect(getTaskRound).toHaveBeenNthCalledWith(1, "t1", 1, expect.anything());
  });

  it("pauses reads off tab and retains only the matching selection", async () => {
    const getTaskRound = vi.fn(async (_task: string, number: number) => detail(number));
    const clientRef = { current: { getTaskRound } as unknown as HubClient };
    const { result, rerender } = renderHook(
      ({ active, number }) => useRoundDetail({ taskId: "t1", number, clientRef, active }),
      { initialProps: { active: false, number: 1 } },
    );
    expect(getTaskRound).not.toHaveBeenCalled();
    rerender({ active: true, number: 1 });
    await waitFor(() => expect(result.current.detail?.number).toBe(1));
    rerender({ active: false, number: 1 });
    expect(result.current.detail?.number).toBe(1);
    rerender({ active: false, number: 2 });
    expect(result.current.detail).toBeNull();
    expect(getTaskRound).toHaveBeenCalledTimes(1);
    rerender({ active: true, number: 2 });
    await waitFor(() => expect(result.current.detail?.number).toBe(2));
    expect(getTaskRound).toHaveBeenCalledTimes(2);
  });

  it("clears detail when there is no Round selected", async () => {
    const getTaskRound = vi.fn();
    const clientRef = { current: { getTaskRound } as unknown as HubClient };
    const { result } = renderHook(() => useRoundDetail({ taskId: "t1", number: null, clientRef }));
    expect(result.current.detail).toBeNull();
    expect(getTaskRound).not.toHaveBeenCalled();
  });
});
