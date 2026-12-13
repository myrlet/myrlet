import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { buildTaskTreeRows } from "../../model/taskTree";
import { makeSnapshot } from "../../test/fixtures";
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

it("lists a finished group under its own heading, apart from finished executions", () => {
  const groupRows = buildTaskTreeRows(
    [
      makeSnapshot("done", { status: "finished", title: "Done execution" }),
      makeSnapshot("group", { kind: "coordination", status: "finished", title: "Done group" }),
    ],
    new Set(),
  );
  render(<TaskListPanel rows={groupRows} workers={[]} selectedTaskId={null} allExpanded={false}
    hasTreeRows={false} filterActive={false} onSelectTask={vi.fn()} onToggleExpand={vi.fn()}
    onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const headings = Array.from(document.querySelectorAll(".list-panel-status-heading"), (node) => node.textContent);
  expect(headings).toEqual(["Finished", "Group finished"]);
  expect(screen.getAllByRole("treeitem").map((row) => row.getAttribute("data-task-id"))).toEqual(["done", "group"]);
  expect(screen.getByRole("img", { name: "Group finished" })).toBeTruthy();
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

it("returns Escape to the List trigger even when a shortcut opened the finder from another control", async () => {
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
  await waitFor(() => expect(document.activeElement).toBe(screen.getByText("List")));
});
