import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { emptyRoundStats, makeDeliverable, makeTaskRecord } from "../../test/fixtures";
import { TaskContext } from "./TaskContext";
import { TaskOverview } from "./TaskOverview";

afterEach(cleanup);

function setup() {
  const task = makeTaskRecord("sample", {
    status: "idle", activityCount: 4, task: { prompt: "Original task" },
    rounds: emptyRoundStats({ observed: 2, settled: 2 }),
  });
  const getTaskActivity = vi.fn();
  const getTaskRound = vi.fn(async (taskId: string, number: number) => ({
    taskId, number, endedAtMs: 42, result: "Last output",
  }));
  const hub = { clientRef: { current: { getTaskRound, getTaskActivity } } } as unknown as WorkspaceHub;
  const openActivity = vi.fn();
  const props = { task, hub, active: true, openActivity, hasOutput: false,
    onCopyText: vi.fn(), onSelect: vi.fn(), onInspectWorkers: vi.fn() };
  return { props, getTaskRound, getTaskActivity, openActivity };
}

it("labels the last settled output separately and links to its round or the full stream", async () => {
  const { props, getTaskRound, getTaskActivity, openActivity } = setup();
  render(<TaskOverview {...props} />);
  expect(await screen.findByText("Last output")).toBeTruthy();
  expect(screen.getByRole("region", { name: "Round 2 result" }).classList.contains("round-result")).toBe(true);
  expect(screen.queryByRole("region", { name: "Task Result" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Open activity" })).toBeNull();
  expect(screen.queryByText(/has a recorded output/)).toBeNull();
  expect(getTaskRound).toHaveBeenCalledWith("sample", 2, expect.any(AbortSignal));
  expect(getTaskActivity).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("View round"));
  expect(openActivity).toHaveBeenCalledWith(2);
  fireEvent.click(screen.getByRole("button", { name: "All activity" }));
  expect(openActivity).toHaveBeenLastCalledWith();
});

const comparable = [1, 2].map(number => ({ taskId: "sample", number, startedAtMs: 0, endedAtMs: number * 100,
  usage: null, reason: null, requestId: null, completedSteps: 0, knownSteps: 0, hasResult: false }));

it.each(["keyboard", "moved away", "pointer"])("handles focus on the last round page: %s", input => {
  const { props } = setup();
  const load = vi.fn();
  const rail = (count: number, loading = false) => (
    <TaskContext {...props} hub={{ ...props.hub, tasks: [], selectedTree: null }} compact
      overviewRounds={comparable.slice(0, count)} hasMoreRounds={count < 2}
      loadingMoreRounds={loading} onLoadMoreRounds={load}
      blockersInReader={false} queueInReader={false} cancellationInReader={false} />
  );
  const view = render(rail(1));
  const more = screen.getByRole("button", { name: "Load more rounds" });
  more.focus();
  fireEvent.click(more, { detail: input === "pointer" ? 1 : 0 });
  view.rerender(rail(1, true));
  fireEvent.click(more);
  expect(load).toHaveBeenCalledOnce();
  const first = screen.getByRole("button", { name: /Round 1/ });
  if (input === "moved away") first.focus();
  view.rerender(rail(2));
  expect(document.activeElement === screen.getByRole("button", { name: /Round 2/ })).toBe(input === "keyboard");
  if (input === "moved away") expect(document.activeElement).toBe(first);
});

it("keeps the round rail in ascending page order and identifies a partial history", () => {
  const { props, openActivity } = setup();
  const task = { ...props.task, rounds: emptyRoundStats({ observed: 3, settled: 3 }) };
  const rail = (overviewRounds: typeof comparable) => (
    <TaskContext {...props} task={task} hub={{ ...props.hub, tasks: [], selectedTree: null }} compact
      overviewRounds={overviewRounds} onSelectRound={openActivity}
      blockersInReader={false} queueInReader={false} cancellationInReader={false} />
  );
  const view = render(rail(comparable));
  expect(screen.getByText("2 of 3 rounds loaded")).toBeTruthy();
  const first = screen.getByRole("button", { name: /Round 1/ });
  first.focus();
  view.rerender(rail([...comparable, { ...comparable[1], number: 3 }]));
  expect(screen.queryByText("2 of 3 rounds loaded")).toBeNull();
  expect(document.activeElement).toBe(first);
  expect(screen.getAllByText(/^Round \d+$/).map(row => row.textContent)).toEqual(["Round 1", "Round 2", "Round 3"]);
  fireEvent.click(screen.getByRole("button", { name: /Round 3/ }));
  expect(openActivity).toHaveBeenCalledWith(3);
});

it("waits for two loaded rounds and prioritizes failure diagnostics", () => {
  const { props } = setup();
  const view = render(<TaskOverview {...props} rounds={comparable.slice(1)} />);
  expect(screen.queryByText("Compare rounds")).toBeNull();
  view.rerender(<TaskOverview {...props} rounds={comparable} />);
  expect(screen.getByText("Compare rounds").closest("details")?.open).toBe(true);
  view.unmount();
  render(<TaskOverview {...props} task={{ ...props.task, status: "failed" }} rounds={comparable} />);
  expect(screen.getByText("Compare rounds").closest("details")?.open).toBe(false);
});

it("keeps instructions expandable and does not load a second timeline below a task result", async () => {
  const { props, getTaskRound, getTaskActivity } = setup();
  const task = makeTaskRecord("sample", { status: "finished", task: props.task.task, rounds: props.task.rounds,
    deliverable: makeDeliverable({ result: { markdown: "Task report", sha256: "a".repeat(64), recordedAtMs: 1 } }) });
  const view = render(<TaskOverview {...props} task={task} hasOutput rounds={comparable} />);
  const panel = screen.getByText("Compare rounds").closest("details")!;
  expect(panel.open).toBe(false);
  expect(await screen.findByText("Task report")).toBeTruthy();
  const summary = screen.getByText("Instructions");
  expect(summary.closest("details")?.open).toBe(false);
  fireEvent.click(summary);
  expect(await screen.findByText("Original task")).toBeTruthy();
  view.rerender(<TaskOverview {...props} task={{ ...task }} hasOutput rounds={[...comparable]} />);
  expect(screen.getByText("Compare rounds").closest("details")).toBe(panel);
  expect(screen.getByText("Instructions").closest("details")?.open).toBe(true);
  expect(getTaskRound).not.toHaveBeenCalled();
  expect(getTaskActivity).not.toHaveBeenCalled();
});

it("does not reuse a prior task's output or an open round as a deliverable", async () => {
  const { props, getTaskRound } = setup();
  const view = render(<TaskOverview {...props} />);
  await screen.findByText("Last output");
  const next = makeTaskRecord("running", { status: "running", rounds: emptyRoundStats({ observed: 1, current: 1 }) });
  view.rerender(<TaskOverview {...props} task={next} />);
  expect(screen.queryByText("Last output")).toBeNull();
  expect(getTaskRound).toHaveBeenCalledTimes(1);
});

it("allows a failed round read to retry without changing views", async () => {
  const { props, getTaskRound } = setup();
  getTaskRound.mockRejectedValueOnce(new Error("Round unavailable"));
  render(<TaskOverview {...props} />);
  fireEvent.click(await screen.findByText("Retry"));
  expect(await screen.findByText("Last output")).toBeTruthy();
});
