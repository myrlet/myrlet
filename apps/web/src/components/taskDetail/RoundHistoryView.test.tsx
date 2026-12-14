/**
 * Round history surface: ascending list, selecting a Round reads its own plan
 * and result. Activity is a separate Task timeline and is not shown here.
 */

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import type { HubClient } from "../../api/client";
import type { RoundDetail, RoundPage } from "../../api/types";
import { emptyRoundStats, makeTaskRecord } from "../../test/fixtures";
import { RoundHistoryView } from "./RoundHistoryView";

afterEach(cleanup);

function summary(number: number, endedAtMs: number | null, reason: RoundDetail["reason"]) {
  return {
    number,
    taskId: "t_rounds",
    startedAtMs: number * 1_000,
    endedAtMs,
    reason,
    requestId: null,
    usage: { inputTokens: 10, outputTokens: 5, cacheReadTokens: null, cacheWriteTokens: null, reasoningTokens: null },
    completedSteps: 1,
    knownSteps: 2,
    hasResult: endedAtMs !== null,
  };
}

function client(): HubClient {
  const rounds: RoundPage = {
    rounds: [summary(1, 1_500, "idle"), summary(2, null, null)],
    nextAfter: null,
  };
  const detail = (number: number): RoundDetail => ({
    ...summary(number, number === 1 ? 1_500 : null, number === 1 ? "idle" : null),
    progress: [{ index: 1, title: `Round ${number} step`, status: "done", estimateMin: 1 }],
    result: number === 1 ? "# Round one result" : null,
  });
  return {
    getTaskRounds: vi.fn(async () => rounds),
    getTaskRound: vi.fn(async (_task: string, number: number) => detail(number)),
  } as unknown as HubClient;
}

function task() {
  return makeTaskRecord("t_rounds", {
    status: "idle",
    rounds: emptyRoundStats({ current: 2, observed: 2, settled: 1, knownSteps: 4, completedSteps: 2, activeMs: 90_000 }),
  });
}

it("lists Rounds ascending and reads the selected Round result", async () => {
  const hub = client();
  const clientRef = { current: hub };
  render(<RoundHistoryView task={task()} clientRef={clientRef} />);

  expect(await screen.findByRole("button", { name: /Round 2, Open/ })).toBeTruthy();
  expect(screen.getByRole("button", { name: /Round 1, Settled · Idle/ })).toBeTruthy();
  await waitFor(() => expect(screen.getByText("Round 2 step")).toBeTruthy());
  expect(screen.getByText("No complete result was captured for this Round.")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: /Round 1, Settled · Idle/ }));
  expect(await screen.findByText("Round one result")).toBeTruthy();
  expect(hub.getTaskRound).toHaveBeenLastCalledWith("t_rounds", 1, expect.anything());
});

it("states the empty history honestly for a Task with no Rounds", async () => {
  const clientRef = {
    current: {
      getTaskRounds: vi.fn(async () => ({ rounds: [], nextAfter: null }) as RoundPage),
    } as unknown as HubClient,
  };
  render(<RoundHistoryView task={makeTaskRecord("empty")} clientRef={clientRef} />);
  expect(
    await screen.findByText("No Rounds yet. A Round opens when execution actually begins."),
  ).toBeTruthy();
  expect(screen.getByText("Select a Round to read its plan and result.")).toBeTruthy();
});
