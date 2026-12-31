import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../../api/client";
import { buildTaskRelationIndex } from "../../model/taskRelations";
import { TaskCardFactsProvider } from "../../state/TaskCardFacts";
import { makeSnapshot, makeTaskRecord } from "../../test/fixtures";
import { AtlasEmptyScope } from "../atlas/AtlasChrome";
import GroupedTaskList from "./GroupedTaskList";

afterEach(cleanup);

it("keeps the list filter usable across empty results and restores navigation order", () => {
  const tasks = [makeSnapshot("one"), makeSnapshot("two")];
  const snapshot = { tasks, workers: [], generatedAtMs: 1, tasksTruncated: false, totalTasks: 2 };
  const onSelectTask = vi.fn();
  render(<AtlasEmptyScope value={{ snapshot, connected: true, currentSpace: "general", catalogReady: true, showAllSpaces: vi.fn() }}>
    <GroupedTaskList tasks={tasks} workers={[]} selectedTaskId={null} onSelectTask={onSelectTask} />
  </AtlasEmptyScope>);
  const filter = screen.getByRole("searchbox", { name: "Filter list tasks" });
  filter.focus();
  const change = (value: string) => fireEvent.change(filter, { target: { value } });
  change("one");
  change("onezzz");
  expect(screen.getByText("No loaded Tasks match the current filters")).toBeTruthy();
  expect(document.activeElement).toBe(filter);
  change("one");
  fireEvent.click(screen.getByRole("button", { name: /Task one/ }));
  expect(onSelectTask).toHaveBeenCalledWith("one", ["one"]);
  change("zzzz");
  fireEvent.click(screen.getByRole("button", { name: "View all Tasks" }));
  expect(document.activeElement).toBe(filter);
  fireEvent.click(screen.getByRole("button", { name: /Task two/ }));
  expect(onSelectTask).toHaveBeenLastCalledWith("two", ["one", "two"]);
});

it("marks a finished row only while its failed run fact is current", async () => {
  const task = makeSnapshot("done", { status: "finished" });
  const record = makeTaskRecord(task.id, { status: "finished", run: {
    executorKind: "codex", model: null, sessionId: null, startedAtMs: 1, endedAtMs: 2, endOutcome: "failed",
  } });
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "getTask").mockResolvedValue({ task: record, related: [], relatedTruncated: false });
  const list = (updatedAtMs: number) => {
    const tasks = [{ ...task, updatedAtMs }];
    return <TaskCardFactsProvider tasks={tasks} graph={buildTaskRelationIndex(tasks)} workers={[]} selected={null} client={client}>
      <GroupedTaskList tasks={tasks} workers={[]} selectedTaskId={null} onSelectTask={vi.fn()} />
    </TaskCardFactsProvider>;
  };
  const view = render(list(record.updatedAtMs));
  const row = await screen.findByRole("button", { name: /Finished · Failed run/ });
  expect(row.textContent).toContain("Failed run");
  view.rerender(list(record.updatedAtMs + 1));
  expect(row.textContent).not.toContain("Failed run");
  expect(row.getAttribute("aria-label")).not.toContain("Failed run");
});
