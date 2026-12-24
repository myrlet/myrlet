/**
 * Round history surface: ascending list, selecting a Round reads its own plan
 * and result. Activity is a separate Task timeline and is not shown here.
 */

import { Activity, useState, type ComponentProps } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import type { HubClient } from "../../api/client";
import type { RoundDetail, RoundPage, TaskRecord } from "../../api/types";
import { emptyRoundStats, makeTaskRecord } from "../../test/fixtures";
import { formatTimestamp } from "../../format";
import { useRoundDetail, useTaskRoundHistory } from "../../state/useRoundHistory";
import { RoundList as HistoryList } from "./RoundList";
import { RoundHistoryView } from "./RoundHistoryView";

afterEach(cleanup);

const onCopyText = vi.fn();
function RoundList({ clientRef, ...props }: Omit<ComponentProps<typeof HistoryList>, "history"> & { clientRef: { current: HubClient } }) {
  const history = useTaskRoundHistory(props.task, clientRef);
  return <HistoryList {...props} history={history} />;
}

function History({ task, clientRef }: { task: TaskRecord; clientRef: { current: HubClient } }) {
  const [selected, select] = useState(task.rounds.observed);
  const read = useRoundDetail({ taskId: task.id, number: selected || null, clientRef, revision: task.updatedAtMs });
  return <>
    <RoundList selectedDetail={read.detail} task={task} clientRef={clientRef} active selectedNumber={selected} select={select} />
    <RoundHistoryView task={task} read={read} available selectedNumber={selected}
      onLatest={() => select(task.rounds.observed)} onCopyText={onCopyText} />
  </>;
}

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
    status: "running",
    rounds: emptyRoundStats({ current: 2, observed: 2, settled: 1, knownSteps: 4, completedSteps: 2, activeMs: 90_000 }),
  });
}

it("shows the latest Idle steps before the result without marking them as live", async () => {
  const hub = client();
  const round = summary(1, 1_500, "idle");
  vi.mocked(hub.getTaskRounds).mockResolvedValue({ rounds: [round], nextAfter: null });
  vi.mocked(hub.getTaskRound).mockResolvedValue({
    ...round, result: "Review requested",
    progress: [
      { index: 1, title: "Create PR", status: "done", estimateMin: 1 },
      { index: 2, title: "Await review", status: "running", estimateMin: 1 },
    ],
  });
  const idle = makeTaskRecord("t_rounds", {
    status: "idle", rounds: emptyRoundStats({ observed: 1, settled: 1, knownSteps: 2, completedSteps: 1 }),
  });
  render(<History task={idle} clientRef={{ current: hub }} />);
  const plan = await screen.findByRole("region", { name: "Execution plan · Round 1" });
  const result = screen.getByRole("region", { name: "Round result" });
  expect(plan.compareDocumentPosition(result) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(plan.textContent).toContain("Await review");
  expect(plan.querySelector(".plan-status")).toBeNull();
});

it("lists Rounds ascending and reads the selected Round result", async () => {
  const hub = client();
  const clientRef = { current: hub };
  const view = render(<History task={task()} clientRef={clientRef} />);

  expect(await screen.findByRole("button", { name: /Round 2, Open/ })).toBeTruthy();
  expect(screen.getByRole("button", { name: /Round 1, Settled · Idle/ })).toBeTruthy();
  await waitFor(() => expect(screen.getByText("Round 2 step")).toBeTruthy());
  expect(screen.getByText("No result yet.")).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Result" })).toBeNull();
  expect(screen.getByText("Elapsed")).toBeTruthy();
  expect(screen.queryByText("Ended")).toBeNull();

  const list = screen.getByRole("region", { name: "Round history" });
  const reader = screen.getByRole("region", { name: "Selected Round" });
  const first = screen.getByRole("button", { name: /Round 1, Settled · Idle/ });
  expect(first.textContent).toContain("1s");
  expect(first.querySelector(".round-row-number")).toBeNull();
  expect(first.querySelector(".round-row-time")?.textContent).toContain(formatTimestamp(1000).slice(-8));
  expect(screen.getByRole("button", { name: /Round 2, Open/ }).querySelector(".round-row-time")?.textContent)
    .toContain(formatTimestamp(2000).slice(-8));
  expect(first.textContent).not.toContain("Round");
  fireEvent.click(first);
  expect(await screen.findByText("Round one result")).toBeTruthy();
  expect(screen.getByRole("region", { name: "Round history" })).toBe(list);
  expect(screen.getByRole("region", { name: "Selected Round" })).not.toBe(reader);
  expect(first.getAttribute("aria-pressed")).toBe("true");
  expect(screen.getByText("Steps").closest("details")?.open).toBe(true);
  const plan = screen.getByRole("region", { name: "Execution plan · Round 1" });
  const result = screen.getByRole("region", { name: "Round result" });
  expect(result.compareDocumentPosition(plan) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  const target = plan.closest<HTMLElement>(".round-plan-target")!;
  target.scrollIntoView = vi.fn();
  expect(screen.getByRole("region", { name: "Selected Round" }).querySelectorAll(".plan-meter")).toHaveLength(1);
  expect(plan.querySelectorAll(".plan-meter")).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: /View plan/ }));
  expect(target.scrollIntoView).toHaveBeenCalledWith({ block: "start" });
  expect(document.activeElement?.contains(plan)).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Copy" }));
  expect(onCopyText).toHaveBeenCalledWith("Round 1 result", "# Round one result");
  expect(screen.getByText("Duration")).toBeTruthy();
  await act(async () => {
    view.rerender(<History task={{ ...task(), updatedAtMs: 123456 }} clientRef={clientRef} />);
  });
  expect(screen.getByText("Round one result")).toBeTruthy();
  expect(first.getAttribute("aria-pressed")).toBe("true");
  expect(hub.getTaskRound).toHaveBeenLastCalledWith("t_rounds", 1, expect.anything());
});

it("steps between Rounds and returns to the latest without stale output", async () => {
  const clientRef = { current: client() };
  render(<History task={task()} clientRef={clientRef} />);
  const previous = await screen.findByRole("button", { name: "Previous round" });
  const next = screen.getByRole("button", { name: "Next round" });
  expect(next.hasAttribute("disabled")).toBe(true);
  fireEvent.click(previous);
  expect(await screen.findByText("Round one result")).toBeTruthy();
  expect(previous.hasAttribute("disabled")).toBe(true);
  fireEvent.click(next);
  expect(await screen.findByText("Round 2 step")).toBeTruthy();
  expect(screen.queryByText("Round one result")).toBeNull();
  fireEvent.click(previous);
  fireEvent.click(await screen.findByRole("button", { name: "Go to latest" }));
  expect(await screen.findByText("Round 2 step")).toBeTruthy();
});

it("keeps an older Round and manually collapsed plan across tab changes and live step updates", async () => {
  const hub = client();
  const clientRef = { current: hub };
  const current = task();
  const history = (visible: boolean, completedSteps = 2) => (
    <Activity mode={visible ? "visible" : "hidden"}>
      <History
        task={{ ...current, rounds: { ...current.rounds, completedSteps } }}
        clientRef={clientRef}
      />
    </Activity>
  );
  const view = render(history(true));
  fireEvent.click(await screen.findByRole("button", { name: "Previous round" }));
  await screen.findByText("Round one result");
  fireEvent.click(screen.getByText("Steps"));
  const pane = screen.getByRole("region", { name: "Selected Round" });
  pane.scrollTop = 150;
  view.rerender(history(false));
  expect(screen.queryByRole("region", { name: "Selected Round" })).toBeNull();
  view.rerender(history(true));
  expect(screen.getByRole("region", { name: "Selected Round" }).scrollTop).toBe(150);
  expect(screen.getByText("Steps").closest("details")?.open).toBe(false);
  const open = { ...summary(2, null, null), completedSteps: 2 };
  vi.mocked(hub.getTaskRounds).mockResolvedValue({ rounds: [summary(1, 1500, "idle"), open], nextAfter: null });
  view.rerender(history(true, 3));
  await waitFor(() => expect(screen.getByRole("button", { name: /Round 2, Open/ }).textContent).toContain("2/2 steps"));
  expect(screen.getByRole("button", { name: /Round 1, Settled/ }).getAttribute("aria-pressed")).toBe("true");
});

it("states the empty history honestly for a Task with no Rounds", async () => {
  const clientRef = {
    current: {
      getTaskRounds: vi.fn(async () => ({ rounds: [], nextAfter: null }) as RoundPage),
    } as unknown as HubClient,
  };
  render(<History task={makeTaskRecord("empty")} clientRef={clientRef} />);
  expect(
    await screen.findByText("No rounds yet."),
  ).toBeTruthy();
  expect(screen.queryByRole("region", { name: "Selected Round" })).toBeNull();
});

it("shows a shared outcome once only for a complete history, retaining individual times and counts", async () => {
  const hub = client();
  const clientRef = { current: hub };
  const rounds = [summary(1, 1500, "idle"), summary(2, 2600, "idle")];
  vi.mocked(hub.getTaskRounds).mockResolvedValue({ rounds, nextAfter: null });
  const list = (observed: number) => <RoundList clientRef={clientRef} active selectedNumber={1}
    task={makeTaskRecord("t_rounds", { rounds: emptyRoundStats({ observed, settled: observed }) })} select={vi.fn()} />;
  const view = render(list(2));
  await screen.findByRole("button", { name: /Round 1, Settled · Idle, result available/ });
  expect(screen.getByText("2 · Idle")).toBeTruthy();
  expect(view.container.querySelectorAll(".round-row-outcome")).toHaveLength(0);
  expect(view.container.querySelectorAll(".round-row-duration")).toHaveLength(2);
  expect(screen.getByTitle("All rounds have results")).toBeTruthy();
  view.rerender(list(3));
  await waitFor(() => expect(view.container.querySelectorAll(".round-row-outcome")).toHaveLength(2));
  expect(screen.queryByTitle("All rounds have results")).toBeNull();
});

it("keeps a live ninth Round distinct from eight idle outcomes and reveals exceptions", async () => {
  const hub = client();
  const rounds = Array.from({ length: 8 }, (_, i) => summary(i + 1, (i + 1) * 1000 + 500, "idle"));
  const open = summary(9, null, null);
  vi.mocked(hub.getTaskRounds).mockResolvedValue({ rounds: [...rounds, open], nextAfter: null });
  const clientRef = { current: hub };
  const list = (completedSteps: number) => <RoundList task={makeTaskRecord("t_rounds", {
    rounds: emptyRoundStats({ observed: 9, current: 9, settled: 8, completedSteps }),
  })} clientRef={clientRef} active={false} selectedNumber={9} select={vi.fn()} />;
  const view = render(list(8));
  const live = await screen.findByRole("button", { name: "Round 9, Open" });
  expect(live.querySelector(".round-row-outcome")?.textContent).toBe("Open");
  expect(screen.getByText("8/9 settled").title).toContain("Idle");
  expect(screen.getByTitle("All settled rounds have results")).toBeTruthy();
  expect(view.container.querySelectorAll(".round-row-time svg")).toHaveLength(0);
  expect(view.container.querySelectorAll(".round-row-outcome")).toHaveLength(1);
  expect(screen.queryByTitle("All rounds have results")).toBeNull();
  vi.mocked(hub.getTaskRounds).mockResolvedValue({ rounds: [summary(1, 1500, "interrupted"), ...rounds.slice(1), open], nextAfter: null });
  view.rerender(list(9));
  await screen.findByText("Interrupted");
  expect(view.container.querySelectorAll(".round-row-outcome")).toHaveLength(2);
  expect(screen.getByText("8/9 settled").title).toContain("7 Idle");
});

it("shows reported token usage per Round including cache totals", async () => {
  const hub = client();
  const amounts = [
    { inputTokens: 654_578, cacheReadTokens: 500_000 },
    { inputTokens: 0, cacheReadTokens: null },
    { inputTokens: null, cacheReadTokens: null },
  ];
  const rounds = amounts.map(({ inputTokens, cacheReadTokens }, index) => ({ ...summary(index + 1, (index + 1) * 1000 + 100, "idle"),
    usage: { inputTokens, outputTokens: null, reasoningTokens: null, cacheReadTokens, cacheWriteTokens: null } }));
  vi.mocked(hub.getTaskRounds).mockResolvedValue({ rounds, nextAfter: null });
  render(<RoundList task={makeTaskRecord("t_rounds", { rounds: emptyRoundStats({ observed: 3, settled: 3 }) })}
    clientRef={{ current: hub }} active={false} selectedNumber={3} select={vi.fn()} />);
  const first = await screen.findByRole("button", { name: /Round 1,/ });
  expect(first.querySelector(".round-row-usage")?.textContent).toBe("1.2M tok");
  expect(first.getAttribute("aria-description")).toContain("1,154,578 reported tokens");
  expect(screen.getByRole("button", { name: /Round 2,/ }).querySelector(".round-row-usage")?.textContent).toBe("0 tok");
  expect(screen.getByRole("button", { name: /Round 3,/ }).querySelector(".round-row-usage")).toBeNull();
});

it("uses the same ordered, weighted step report in both panes even if the summary lags", async () => {
  const hub = client();
  vi.mocked(hub.getTaskRound).mockResolvedValueOnce({
    ...summary(2, null, null), completedSteps: 2, knownSteps: 3, result: null,
    progress: [
      { index: 3, title: "Check", status: "running", estimateMin: 6 },
      { index: 1, title: "Build", status: "done", estimateMin: 2 },
      { index: 2, title: "Lint", status: "skipped", estimateMin: 1 },
    ],
  });
  const view = render(<History task={task()} clientRef={{ current: hub }} />);
  await screen.findByText("Check");
  const selected = view.container.querySelector('.round-row[aria-pressed="true"]')!;
  expect(selected.querySelector(".round-row-steps")?.textContent).toContain("2/3 steps");
  const meters = view.container.querySelectorAll(".plan-meter");
  expect(meters).toHaveLength(2);
  for (const meter of meters) {
    expect(meter.getAttribute("aria-valuenow")).toBe("2");
    expect(Array.from(meter.children, item => [item.getAttribute("data-status"), (item as HTMLElement).style.flexGrow]))
      .toEqual([["done", "2"], ["skipped", "1"], ["running", "6"]]);
  }
  expect(hub.getTaskRound).toHaveBeenCalledTimes(1);
});

it("keeps historical running segments muted in both panes even before the list catches up", async () => {
  const hub = client();
  vi.mocked(hub.getTaskRound).mockResolvedValueOnce({
    ...summary(2, 3_000, "idle"), result: null, hasResult: false,
    progress: [{ index: 1, title: "Last step", status: "running", estimateMin: 1 }],
  });
  const view = render(<History task={task()} clientRef={{ current: hub }} />);
  await screen.findByText("Last step");
  expect(screen.getByRole("button", { name: /Round 2, Settled · Idle/ }).hasAttribute("data-open")).toBe(false);
  expect(view.container.querySelectorAll('.plan-meter[data-historical] [data-status="running"]')).toHaveLength(2);
});

it("shows neither meter when the selected report has no plan", async () => {
  const hub = client();
  vi.mocked(hub.getTaskRound).mockResolvedValueOnce({ ...summary(2, null, null), result: null, progress: null });
  const view = render(<History task={task()} clientRef={{ current: hub }} />);
  await screen.findByText("Not reported");
  const selected = await screen.findByRole("button", { name: /Round 2, Open/ });
  expect(selected.getAttribute("aria-description")).toContain("No steps reported");
  expect(selected.querySelector(".round-row-steps")).toBeNull();
  expect(selected.querySelector(".round-completion")).toBeNull();
  expect(view.container.querySelector(".plan-meter")).toBeNull();
  expect(view.container.querySelectorAll(".round-summary-fill")).toHaveLength(1);
});

it("keeps arrow keys inside the Round list and moves focus off a disabled endpoint", async () => {
  render(<History task={task()} clientRef={{ current: client() }} />);
  const first = await screen.findByRole("button", { name: /Round 1, Settled/ });
  const last = screen.getByRole("button", { name: /Round 2, Open/ });
  last.focus();
  expect(fireEvent.keyDown(last, { key: "ArrowUp" })).toBe(false);
  expect(document.activeElement).toBe(first);
  expect(first.getAttribute("aria-pressed")).toBe("true");
  expect(fireEvent.keyDown(first, { key: "ArrowUp" })).toBe(false);
  fireEvent.keyDown(first, { key: "End" });
  expect(document.activeElement).toBe(last);
  fireEvent.click(screen.getByRole("button", { name: "Previous round" }));
  expect(document.activeElement).toBe(first);
  await screen.findByText("Round one result");
});

it("keeps the selected detail in a paged rail and merges it once when its page arrives", async () => {
  const hub = client();
  const rounds = Array.from({ length: 23 }, (_, i) => summary(i + 1, (i + 1) * 1000 + 500, "idle"));
  vi.mocked(hub.getTaskRounds).mockResolvedValueOnce({ rounds: rounds.slice(0, 20), nextAfter: 20 })
    .mockResolvedValueOnce({ rounds: rounds.slice(20), nextAfter: null });
  const current = { ...task(), rounds: emptyRoundStats({ observed: 23, settled: 23 }) };
  const view = render(<History task={current} clientRef={{ current: hub }} />);
  const latest = await screen.findByRole("button", { name: /Round 23,/ });
  expect(latest.getAttribute("aria-pressed")).toBe("true");
  expect(hub.getTaskRounds).toHaveBeenCalledTimes(1);
  const more = screen.getByRole("button", { name: /Load more/ });
  more.focus();
  fireEvent.click(more);
  const firstNew = await screen.findByRole("button", { name: /Round 21,/ });
  expect(document.activeElement).toBe(firstNew);
  expect(view.container.querySelectorAll(".round-row")).toHaveLength(23);
  expect(screen.getAllByRole("button", { name: /Round 23,/ })).toHaveLength(1);
  expect(screen.queryByRole("button", { name: /Load more/ })).toBeNull();
});

it("retries only the selected Round and leaves focus in the restored reader", async () => {
  const hub = client();
  vi.mocked(hub.getTaskRound).mockRejectedValueOnce(new Error("Round unavailable"));
  render(<History task={task()} clientRef={{ current: hub }} />);
  const retry = await screen.findByRole("button", { name: "Retry" });
  retry.focus();
  fireEvent.click(retry);
  await screen.findByText("Round 2 step");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("region", { name: "Selected Round" }));
  expect(hub.getTaskRound).toHaveBeenCalledTimes(2);
  expect(hub.getTaskRounds).toHaveBeenCalledTimes(1);
});

it("identifies a source beyond the page without fetching or inventing a Round", async () => {
  const hub = client();
  vi.mocked(hub.getTaskRounds).mockResolvedValueOnce({ rounds: [summary(1, 1500, "idle")], nextAfter: 1 })
    .mockResolvedValueOnce({ rounds: [summary(2, null, null)], nextAfter: null });
  const view = render(<div className="bench-split">
    <RoundList task={task()} clientRef={{ current: hub }} active={false} selectedNumber={2} select={vi.fn()} />
    <button data-source-round={2}>Registered artifact</button>
    <button data-source-round={3}>Ahead of lifecycle</button>
  </div>);
  const more = await screen.findByRole("button", { name: /Load more/ });
  fireEvent.pointerOver(screen.getByText("Ahead of lifecycle"));
  expect(screen.queryByText(/Source ·/)).toBeNull();
  const artifact = screen.getByText("Registered artifact");
  act(() => artifact.focus());
  expect(screen.getByText("Source · 2")).toBeTruthy();
  expect(view.container.querySelector("[data-highlighted]")).toBeNull();
  expect(hub.getTaskRounds).toHaveBeenCalledTimes(1);
  act(() => more.focus());
  fireEvent.click(more);
  // Return to the artifact while its source page is still in flight.
  act(() => artifact.focus());
  const row = await screen.findByRole("button", { name: /Round 2,/ });
  expect(document.activeElement).toBe(artifact);
  expect(row.hasAttribute("data-highlighted")).toBe(true);
  expect(screen.queryByText(/Source ·/)).toBeNull();
  expect(hub.getTaskRound).not.toHaveBeenCalled();
});

it("highlights a reported source without selecting it and clears it for unattributed records", async () => {
  const select = vi.fn();
  const view = render(<div className="bench-split">
    <RoundList task={task()} clientRef={{ current: client() }} active={false} selectedNumber={2} select={select} />
    <button data-source-round={1}>Registered link</button>
    <button data-source-round={2}>Current plan</button>
    <button>Unknown</button>
  </div>);
  const first = await screen.findByRole("button", { name: /Round 1,/ });
  const second = screen.getByRole("button", { name: /Round 2,/ });
  fireEvent.pointerOver(screen.getByText("Registered link"));
  expect(first.hasAttribute("data-highlighted")).toBe(true);
  fireEvent.focusIn(screen.getByText("Current plan"));
  expect(second.hasAttribute("data-highlighted")).toBe(true);
  expect(first.hasAttribute("data-highlighted")).toBe(false);
  fireEvent.pointerOver(screen.getByText("Unknown"));
  expect(view.container.querySelector("[data-highlighted]")).toBeNull();
  expect(select).not.toHaveBeenCalled();
});

it.each([
  [{ toolDurationMs: 0, toolCallCount: 0, toolErrorCount: 0 }, "0 calls · 0ms · 0 errors"],
  [{ toolDurationMs: 62000, toolCallCount: 5, toolErrorCount: 1 }, "5 calls · 1m 2s · 1 error"],
  [{ toolDurationMs: 95 }, "95ms"],
  [{}, null],
] as const)("shows observed tool metrics without guessing missing values %j", async (metrics, text) => {
  const hub = client();
  vi.mocked(hub.getTaskRound).mockResolvedValueOnce({
    ...summary(2, 82000, "idle"), ...metrics, result: null, progress: null,
  });
  render(<History task={task()} clientRef={{ current: hub }} />);
  await screen.findByText("Duration");
  if (text) expect(screen.getByText(text)).toBeTruthy();
  else expect(screen.queryByText("Tools")).toBeNull();
});
