import { makeSnapshot, makeWorker } from "../test/fixtures";
import { buildTaskRelationIndex } from "../model/taskRelations";
import { DispatchProvider } from "../state/DispatchContext";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import type { useSpaceFeed } from "../state/useSpaceFeed";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ALL_TASKS } from "../model/taskSpaces";
import { SpacePicker } from "./SpacePicker";

afterEach(cleanup);

it("does not mark All Tasks selected when no Space is selected", () => {
  const select = vi.fn();
  render(<SpacePicker spaces={[]} currentSpace={null} totalTaskCount={0} onSelectSpace={select} />);
  fireEvent.click(screen.getByRole("button", { name: "Space: none. Choose Space" }));
  const all = screen.getByRole("menuitemradio", { name: /All Tasks/ });
  expect(all.getAttribute("aria-checked")).toBe("false");
  fireEvent.click(all);
  expect(select).toHaveBeenCalledWith(ALL_TASKS, expect.anything());
});

it("closes the Space menu immediately on selection, including the current space", () => {
  const select = vi.fn();
  render(
    <SpacePicker
      spaces={[{ id: "docs", name: "Docs", taskCount: 2 }]}
      currentSpace={ALL_TASKS}
      totalTaskCount={2}
      onSelectSpace={select}
    />,
  );
  for (const name of [/All Tasks/, /Docs/]) {
    fireEvent.click(screen.getByRole("button", { name: /Choose Space/ }));
    fireEvent.click(screen.getByRole("menuitemradio", { name }));
    expect(screen.queryByRole("menu")).toBeNull();
  }
  expect(select).toHaveBeenCalledWith("docs", expect.anything());
});

it("labels the three signals separately and excludes archived failures and offline claims from live counts", () => {
  const tasks = [
    makeSnapshot("run", { status: "running", workerOnline: true, claimedWorkerId: "online" }),
    makeSnapshot("stale", { status: "running", claimedWorkerId: "lost" }),
    makeSnapshot("old", { status: "failed", archivedAtMs: 1 }),
  ];
  const workers = [makeWorker("online"), makeWorker("lost", { online: false })];
  const view = render(<TaskCardFactsProvider tasks={tasks} graph={buildTaskRelationIndex(tasks)} workers={workers}
    client={null} selected={null} connected inboxSummaryByTask={new Map([["run", { taskId: "run", pendingDecisionCount: 2, unreadNoticeCount: 0 }]])}>
    <DispatchProvider tasks={tasks} connected client={null} byWorker={false} inspect={vi.fn()}
      feed={{ messages: [], arrivals: [] } as unknown as ReturnType<typeof useSpaceFeed>}>
      <SpacePicker spaces={[{ id: "general", name: "General", taskCount: 3 }]} currentSpace="general"
        totalTaskCount={3} onSelectSpace={vi.fn()} />
    </DispatchProvider>
  </TaskCardFactsProvider>);
  expect(view.getByRole("button", { name: /2 pending decisions, 1 running, 1 alert/ })).toBeTruthy();
});
