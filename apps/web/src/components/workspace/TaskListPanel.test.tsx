import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { buildTaskTreeRows } from "../../model/taskTree";
import { emptyRoundStats, makeDeliverable, makeSnapshot, makeTaskRecord } from "../../test/fixtures";
import { TaskClockProvider } from "../../state/TaskClockContext";
import { TaskListPanel } from "./TaskListPanel";

const rows = buildTaskTreeRows([makeSnapshot("a"), makeSnapshot("b")], new Set());
afterEach(cleanup);

it("navigates from search and rows, scrolls the highlight and distinguishes Enter from Shift+Enter", () => {
  const select = vi.fn();
  const inspect = vi.fn();
  render(<TaskListPanel rows={rows} workers={[]} selectedTaskId={null} allExpanded={false}
    hasTreeRows={false} filterActive={false} onSelectTask={select} onOpenDetail={inspect}
    onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const input = screen.getByRole("combobox");
  const [first, second] = screen.getAllByRole("treeitem");
  second.scrollIntoView = vi.fn();
  first.scrollIntoView = vi.fn();
  fireEvent.keyDown(input, { key: "ArrowDown" });
  expect(second.getAttribute("aria-selected")).toBe("true");
  expect(second.scrollIntoView).toHaveBeenCalledWith({block: "nearest"});
  fireEvent.keyDown(input, { key: "Enter" });
  expect(inspect.mock.calls).toEqual([[rows[1].id, rows.map(row => row.id)]]);
  act(() => second.focus());
  fireEvent.keyDown(second, { key: "ArrowUp" });
  expect(document.activeElement).toBe(first);
  fireEvent.keyDown(first, { key: "Enter", shiftKey: true });
  expect(select.mock.calls).toEqual([[rows[0].id]]);
});

it("expands and collapses a subtree from the row control", () => {
  const parent = makeSnapshot("parent");
  const child = makeSnapshot("child", { parentTaskId: parent.id, rootTaskId: parent.id, depth: 1 });
  const treeRows = buildTaskTreeRows([parent, child], new Set([parent.id]));
  const toggle = vi.fn();
  render(<TaskListPanel rows={treeRows} workers={[]} selectedTaskId={null} allExpanded={false}
    hasTreeRows filterActive={false} onSelectTask={vi.fn()} onToggleExpand={toggle}
    onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const rows = screen.getAllByRole("treeitem");
  expect(rows[0].getAttribute("aria-expanded")).toBe("true");
  expect(rows).toHaveLength(2);
  fireEvent.click(screen.getByRole("button", { name: "Collapse subtasks" }));
  expect(toggle).toHaveBeenCalledWith(parent.id);
});

it("keeps a held child under its idle parent and reports measured time independently of steps", () => {
  const parent = makeSnapshot("parent", {
    status: "idle", title: "Build release",
    rounds: emptyRoundStats({ observed: 1, settled: 1, activeMs: 74000, knownSteps: 2, completedSteps: 2 }),
  });
  const child = makeSnapshot("check", { parentTaskId: parent.id, status: "held", title: "Verify" });
  const tree = buildTaskTreeRows([child, parent], new Set([parent.id]));
  const inspect = vi.fn();
  render(<TaskListPanel rows={tree} workers={[]} selectedTaskId={null} allExpanded hasTreeRows filterActive={false}
    onSelectTask={vi.fn()} onOpenDetail={inspect} onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()}
    onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const [first, second] = screen.getAllByRole("treeitem");
  expect(first.textContent).toContain("Build release");
  expect(first.textContent).toContain("1m 14s");
  expect(second.getAttribute("aria-level")).toBe("2");
  fireEvent.click(second);
  expect(inspect).toHaveBeenCalledWith("check", ["parent", "check"]);
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "held" } });
  expect(screen.getByRole("treeitem").getAttribute("aria-level")).toBe("1");
});

it("names Shift+Enter as Locate and Enter as Details in the footer", () => {
  render(<TaskListPanel rows={rows} workers={[]} selectedTaskId={null} allExpanded={false}
    hasTreeRows={false} filterActive={false} onSelectTask={vi.fn()} onOpenDetail={vi.fn()}
    onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const footer = document.querySelector(".list-panel-keyboard") as HTMLElement;
  expect(footer.textContent).toContain("Locate on canvas");
  expect(footer.textContent).toContain("Open details");
  expect(footer.textContent).not.toMatch(/↵\s*Open\b/);
});

it("returns Escape to the invoking control when a shortcut opens the finder", async () => {
  function Harness() {
    const [open, setOpen] = useState(false);
    const trigger = useRef<HTMLButtonElement>(null);
    return <><button ref={trigger}>List</button><button onKeyDown={() => setOpen(true)}>Canvas</button>
      {open && <TaskListPanel rows={rows} workers={[]} selectedTaskId={null} allExpanded={false}
        hasTreeRows={false} filterActive={false} onSelectTask={vi.fn()} onToggleExpand={vi.fn()}
        onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={() => setOpen(false)} returnFocusRef={trigger} />}</>;
  }
  render(<Harness />);
  const opener = screen.getByText("Canvas");
  opener.focus();
  fireEvent.keyDown(opener, { key: "k", metaKey: true });
  fireEvent.keyDown(screen.getByRole("combobox"), { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
  await waitFor(() => expect(document.activeElement).toBe(opener));
});

it("finds a child by its reported Harness while keeping the worker and steps", () => {
  const parent = makeSnapshot("parent");
  const child = makeSnapshot("check", { parentTaskId: parent.id, rootTaskId: parent.id, executorKind: "codex",
    title: "Verify", status: "running", claimedWorkerId: "local", rounds: emptyRoundStats({ knownSteps: 5, completedSteps: 2 }) });
  const tree = [parent, child];
  render(<TaskListPanel rows={buildTaskTreeRows(tree, new Set())} getSearchRows={() => buildTaskTreeRows(tree, new Set([parent.id]))}
    workers={[]} selectedTaskId={null} allExpanded={false} hasTreeRows filterActive={false} onSelectTask={vi.fn()}
    onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "Codex" } });
  const item = screen.getByRole("treeitem");
  expect(item.textContent).toContain("Verify");
  expect(item.textContent).toContain("2/5");
  expect(item.querySelector(".list-panel-slot-worker")?.textContent).toContain("local");
  expect(screen.getByRole("img", { name: "Harness · Codex" })).toBeTruthy();
});

it("finds a collapsed child by handle and restores the tree when the query clears", () => {
  const parent = makeSnapshot("root");
  const child = makeSnapshot("child", { parentTaskId: parent.id, rootTaskId: parent.id, handle: "review-a3" });
  const tasks = [parent, child];
  const inspect = vi.fn();
  render(<TaskListPanel rows={buildTaskTreeRows(tasks, new Set())} getSearchRows={() => buildTaskTreeRows(tasks, new Set([parent.id]))}
    workers={[]} selectedTaskId={null} allExpanded={false} hasTreeRows filterActive={false} onSelectTask={vi.fn()}
    onOpenDetail={inspect} onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const input = screen.getByRole("combobox");
  fireEvent.change(input, { target: { value: " @REVIEW-A3 " } });
  expect(screen.getByText("@review-a3")).toBeTruthy();
  fireEvent.keyDown(input, { key: "Enter" });
  expect(inspect).toHaveBeenCalledWith("child", ["child"]);
  fireEvent.keyDown(input, { key: "Escape" });
  expect(screen.getByRole("treeitem").getAttribute("data-task-id")).toBe("root");
});

it("drops the PR column and header when no rendered row has a GitHub PR", () => {
  render(<TaskListPanel rows={rows} workers={[]} selectedTaskId={null} allExpanded={false}
    hasTreeRows={false} filterActive={false} onSelectTask={vi.fn()} onToggleExpand={vi.fn()}
    onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  expect(document.querySelector(".list-panel-col-head .list-panel-pr")).toBeNull();
  expect(document.querySelectorAll(".list-panel-row .list-panel-pr")).toHaveLength(0);
  expect(document.querySelector(".list-panel-rows")?.getAttribute("data-pr")).toBe("false");
});

it("keeps the PR column and aligned placeholders when rendering a mixed PR result set", () => {
  const withPr = makeTaskRecord("with-pr", {
    createdAtMs: 1,
    task: {title: "Ship change"},
    deliverable: makeDeliverable({
      links: [{ id: "pr", title: null, url: "https://github.com/acme/demo/pull/42" }],
    }),
  });
  const withoutPr = makeSnapshot("without-pr", { createdAtMs: 2, title: "Plain task" });
  render(<TaskListPanel rows={buildTaskTreeRows([withPr, withoutPr], new Set())} workers={[]}
    selectedTaskId={null} allExpanded={false} hasTreeRows={false} filterActive={false}
    onSelectTask={vi.fn()} onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()}
    onClearFilters={vi.fn()} onClose={vi.fn()} />);
  expect(document.querySelector(".list-panel-col-head .list-panel-pr")?.textContent).toBe("PR");
  expect(document.querySelector(".list-panel-rows")?.getAttribute("data-pr")).toBe("true");
  const prRow = document.querySelector('[data-task-id="with-pr"]')!;
  expect(prRow.querySelector(".list-panel-pr a")?.getAttribute("href")).toBe("https://github.com/acme/demo/pull/42");
  const plainRow = document.querySelector('[data-task-id="without-pr"]')!;
  expect(plainRow.querySelector(".list-panel-pr")?.textContent).toBe("—");
  expect(plainRow.querySelector(".list-panel-pr")?.getAttribute("data-empty")).toBe("true");
});

it("leaves composing input alone and clears search before closing from a row", () => {
  const inspect = vi.fn();
  const close = vi.fn();
  render(<TaskListPanel rows={rows} workers={[]} selectedTaskId={null} allExpanded={false}
    hasTreeRows={false} filterActive={false} onSelectTask={vi.fn()} onOpenDetail={inspect}
    onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={close} />);
  const input = screen.getByRole<HTMLInputElement>("combobox");
  fireEvent.change(input, { target: { value: rows[0].title } });
  fireEvent.keyDown(input, { key: "Enter", isComposing: true });
  expect(inspect).not.toHaveBeenCalled();
  const row = screen.getAllByRole("treeitem")[0];
  act(() => row.focus());
  fireEvent.keyDown(row, { key: "Escape" });
  expect(input.value).toBe("");
  expect(document.activeElement).toBe(input);
  expect(close).not.toHaveBeenCalled();
});

it("updates search result ages even when the filtered task facts have not changed", () => {
  vi.useFakeTimers();
  try {
    const tasks = buildTaskTreeRows([makeSnapshot("clock", { title: "Check timer", updatedAtMs: Date.now() })], new Set());
    const view = render(<TaskClockProvider>
      <TaskListPanel rows={tasks} workers={[]} selectedTaskId={null} allExpanded={false} hasTreeRows={false}
        filterActive={false} onSelectTask={vi.fn()} onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()}
        onClearFilters={vi.fn()} onClose={vi.fn()} />
    </TaskClockProvider>);
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "timer" } });
    expect(screen.getByText("just now")).toBeTruthy();
    act(() => { vi.advanceTimersByTime(5000); });
    expect(screen.getByText("5s ago")).toBeTruthy();
    view.unmount();
  } finally {
    vi.useRealTimers();
  }
});
