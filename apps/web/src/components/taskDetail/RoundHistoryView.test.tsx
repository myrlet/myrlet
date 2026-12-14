/**
 * Round history surface: ascending list, Load more, selecting a Round reads its
 * detail and a round-filtered Activity page. Facts stay honest: an Open Round is
 * labelled Open, a missing result is stated, and a Step count is the Round's own.
 */

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import type { HubClient } from "../../api/client";
import type { RoundDetail, RoundPage, TaskActivityResponse } from "../../api/types";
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
  const activity = (round?: number | null): TaskActivityResponse => ({
    taskId: "t_rounds",
    items: [
      {
        seq: round === 1 ? 1 : 40,
        kind: "message",
        data: { role: "assistant", status: "completed", text: `Round ${round} activity` },
        roundNumber: round ?? null,
      },
      {
        seq: round === 1 ? 2 : 41,
        kind: "toolCall",
        data: { status: "completed", name: "Bash" },
        parentSeq: round === 1 ? 1 : 40,
        roundNumber: round ?? null,
      },
    ],
    nextSeq: null,
    truncated: false,
  });
  return {
    getTaskRounds: vi.fn(async () => rounds),
    getTaskRound: vi.fn(async (_task: string, number: number) => detail(number)),
    getTaskActivity: vi.fn(async (_task: string, _after: unknown, _limit: unknown, _signal: unknown, round?: number | null) =>
      activity(round),
    ),
  } as unknown as HubClient;
}

function task() {
  return makeTaskRecord("t_rounds", {
    status: "idle",
    rounds: emptyRoundStats({ current: 2, observed: 2, settled: 1, knownSteps: 4, completedSteps: 2, activeMs: 90_000 }),
  });
}

it("lists Rounds ascending, labels the Open Round, and reads a selected Round's detail and Activity", async () => {
  const hub = client();
  const clientRef = { current: hub };
  render(<RoundHistoryView task={task()} clientRef={clientRef} onCopyText={vi.fn()} />);

  // The open Round is selected by default; its own result is absent and stated.
  expect(await screen.findByRole("button", { name: /Round 2, Open/ })).toBeTruthy();
  expect(screen.getByRole("button", { name: /Round 1, Settled · Idle/ })).toBeTruthy();
  await waitFor(() => expect(screen.getByText("Round 2 step")).toBeTruthy());
  expect(screen.getByText("No complete result was captured for this Round.")).toBeTruthy();
  expect(await screen.findByText("Round 2 activity")).toBeTruthy();
  // A reported native parent groups its child by indentation, never by reordering.
  expect(document.querySelector('.activity-row[data-native-child="true"]')).not.toBeNull();
  // The round filter is passed to the Activity read.
  expect(hub.getTaskActivity).toHaveBeenCalledWith("t_rounds", null, expect.any(Number), expect.anything(), 2);

  // Selecting the settled Round reads its result and its round-filtered Activity.
  fireEvent.click(screen.getByRole("button", { name: /Round 1, Settled · Idle/ }));
  expect(await screen.findByText("Round one result")).toBeTruthy();
  expect(await screen.findByText("Round 1 activity")).toBeTruthy();
  expect(hub.getTaskRound).toHaveBeenLastCalledWith("t_rounds", 1, expect.anything());
});

it("re-reads round-filtered Activity on an invalidation hint even when the count is unchanged", async () => {
  let text = "Round 2 activity";
  const hub = client();
  (hub.getTaskActivity as ReturnType<typeof vi.fn>).mockImplementation(
    async (_task: string, _after: unknown, _limit: unknown, _signal: unknown, round?: number | null) => ({
      taskId: "t_rounds",
      items: [
        {
          seq: round === 1 ? 1 : 40,
          kind: "message",
          data: { role: "assistant", status: "completed", text },
          roundNumber: round ?? null,
        },
      ],
      nextSeq: null,
      truncated: false,
    }) as TaskActivityResponse,
  );
  const clientRef = { current: hub };
  const { rerender } = render(
    <RoundHistoryView task={task()} clientRef={clientRef} activityHint={null} onCopyText={vi.fn()} />,
  );
  expect(await screen.findByText("Round 2 activity")).toBeTruthy();
  const reads = (hub.getTaskActivity as ReturnType<typeof vi.fn>).mock.calls.length;

  // The same `activityCount`; only an in-place item changed. The SSE hint must refresh it.
  text = "Round 2 activity, completed";
  rerender(
    <RoundHistoryView
      task={task()}
      clientRef={clientRef}
      activityHint={{ taskId: "t_rounds", revision: 1 }}
      onCopyText={vi.fn()}
    />,
  );
  expect(await screen.findByText("Round 2 activity, completed")).toBeTruthy();
  expect((hub.getTaskActivity as ReturnType<typeof vi.fn>).mock.calls.length).toBeGreaterThan(reads);
});

it("states the empty history honestly for a Task with no Rounds", async () => {
  const clientRef = {
    current: {
      getTaskRounds: vi.fn(async () => ({ rounds: [], nextAfter: null }) as RoundPage),
    } as unknown as HubClient,
  };
  render(<RoundHistoryView task={makeTaskRecord("empty")} clientRef={clientRef} onCopyText={vi.fn()} />);
  expect(
    await screen.findByText("No Rounds yet. A Round opens when execution actually begins."),
  ).toBeTruthy();
  expect(screen.getByText("Select a Round to read its plan, result and Activity.")).toBeTruthy();
});
