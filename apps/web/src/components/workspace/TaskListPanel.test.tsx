import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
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
  expect(select.mock.calls).toEqual([[rows[1].id]]);
  act(() => second.focus());
  fireEvent.keyDown(second, { key: "ArrowUp" });
  expect(document.activeElement).toBe(first);
  fireEvent.keyDown(first, { key: "Enter", shiftKey: true });
  expect(inspect.mock.calls).toEqual([[rows[0].id]]);
});

it("returns Escape to the List trigger even when a shortcut opened the finder from another control", () => {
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
  expect(document.activeElement).toBe(screen.getByText("List"));
});
