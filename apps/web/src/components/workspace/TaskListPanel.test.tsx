import { HubClient } from "../../api/client";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { buildTaskTreeRows } from "../../model/taskTree";
import { emptyRoundStats, makeDeliverable, makeSnapshot, makeTaskRecord, makeWorker } from "../../test/fixtures";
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

it("distinguishes finished groups and executions on their own rows", () => {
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
  const labels = screen.getAllByRole("treeitem").map(row => row.querySelector(".status-label")?.textContent);
  expect(labels).toEqual(["Finished", "Group finished"]);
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

it("searches the Hub without stale hits, treats snippets as text and opens a task outside the loaded tree", async () => {
  const client = new HubClient({ baseUrl: "" });
  const inspect = vi.fn();
  const hit = { kind: "task" as const, id: "remote", spaceId: "other", timestampMs: 123, snippet: "<img src=x> <mark>482</mark>" };
  let finish!: (page: { results: typeof hit[] }) => void;
  const search = vi.spyOn(client, "search").mockReturnValueOnce(new Promise(resolve => { finish = resolve; }))
    .mockResolvedValue({ results: [hit, { ...hit, kind: "doc", id: "space:other:memory" }] });
  render(<TaskListPanel rows={rows} workers={[]} selectedTaskId={null} allExpanded={false}
    searchSession={{ clientRef: { current: client }, failSession: vi.fn() }}
    hasTreeRows={false} filterActive={false} onSelectTask={vi.fn()} onOpenDetail={inspect}
    onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const input = screen.getByRole("combobox");
  fireEvent.change(input, { target: { value: "界".repeat(86) } });
  expect(screen.getByText(/256 UTF-8 bytes/)).toBeTruthy();
  expect(search).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: "stale" } });
  await waitFor(() => expect(search).toHaveBeenCalledTimes(1));
  fireEvent.change(input, { target: { value: "482" } });
  expect(search.mock.calls[0][1]?.aborted).toBe(true);
  await waitFor(() => expect(screen.getAllByRole("treeitem")).toHaveLength(2));
  expect(screen.getByRole("heading", { name: "Results" }).nextElementSibling?.textContent).toBe("2");
  await act(async () => finish({ results: [{ ...hit, snippet: "old match" }] }));
  expect(screen.queryByText("old match")).toBeNull();
  expect(document.querySelectorAll(".finder-hit mark")).toHaveLength(2);
  expect(document.querySelector(".finder-hit img")).toBeNull();
  fireEvent.keyDown(input, { key: "Enter" });
  expect(inspect).toHaveBeenCalledWith("remote", ["remote"]);
  fireEvent.keyDown(input, { key: "ArrowDown" });
  fireEvent.keyDown(input, { key: "Enter" });
  expect(useWorkspaceStore.getState().surface).toEqual({ kind: "documents", source: { id: "space:other:memory", spaceId: "other", term: "482" } });
  useWorkspaceStore.getState().resetWorkspaceUi();
  fireEvent.click(screen.getByRole("button", { name: "Documents" }));
  await waitFor(() => expect(search).toHaveBeenLastCalledWith("482", expect.any(AbortSignal), "doc"));
});

it("merges matching Hub excerpts into local tasks and steps through each task once", async () => {
  const client = new HubClient({ baseUrl: "" });
  const inspect = vi.fn();
  const hit = { kind: "task" as const, id: "local", spaceId: "demo", timestampMs: 123, snippet: "Found <mark>timeline</mark> in output" };
  vi.spyOn(client, "search").mockResolvedValue({ results: [hit, { ...hit, id: "remote" }] });
  const local = buildTaskTreeRows([makeSnapshot("local", { title: "Slot timeline" })], new Set());
  render(<TaskListPanel rows={local} workers={[]} selectedTaskId={null} allExpanded={false}
    searchSession={{ clientRef: { current: client }, failSession: vi.fn() }}
    hasTreeRows={false} filterActive={false} onSelectTask={vi.fn()} onOpenDetail={inspect}
    onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const input = screen.getByRole("combobox");
  fireEvent.change(input, { target: { value: "timeline" } });
  const first = screen.getByRole("treeitem");
  const count = screen.getByRole("heading", { name: "Results" }).nextElementSibling!;
  expect(count.textContent).toBe("1");
  await waitFor(() => expect(count.textContent).toBe("2"));
  expect(screen.getAllByRole("treeitem")).toHaveLength(2);
  expect(screen.queryByText(/Across the Hub|Hub results ·|Local tasks/)).toBeNull();
  expect(first.querySelector("mark")?.textContent).toBe("timeline");
  expect(first.querySelector(".list-panel-pr, .list-panel-slot-duration")).toBeNull();
  fireEvent.keyDown(input, { key: "Enter" });
  fireEvent.keyDown(input, { key: "ArrowDown" });
  fireEvent.keyDown(input, { key: "Enter" });
  expect(inspect.mock.calls).toEqual([["local", ["local", "remote"]], ["remote", ["local", "remote"]]]);
});

it("keeps one enriched task row when switching from All to Tasks & results", async () => {
  const client = new HubClient({ baseUrl: "" });
  const inspect = vi.fn();
  const select = vi.fn();
  const task = makeSnapshot("mo-010", {
    title: "Wire", status: "running", spaceId: "demo", claimedWorkerId: "relay",
    rounds: emptyRoundStats({ knownSteps: 5, completedSteps: 2 }),
  });
  const local = buildTaskTreeRows([task], new Set());
  const hit = { kind: "task" as const, id: "mo-010", spaceId: "demo", timestampMs: 123,
    snippet: "Found <mark>wire</mark> <img src=x> in output" };
  let finish!: (page: { results: typeof hit[] }) => void;
  const search = vi.spyOn(client, "search").mockImplementation((_query, _signal, kind) =>
    kind === "task"
      ? new Promise(resolve => { finish = resolve; })
      : Promise.resolve({ results: [hit] }));
  render(<TaskListPanel rows={local} workers={[makeWorker("relay", { name: "Relay" })]} selectedTaskId={null} allExpanded={false}
    searchSession={{ clientRef: { current: client }, failSession: vi.fn() }}
    canvasTaskIds={new Set(["mo-010"])}
    hasTreeRows={false} filterActive={false} onSelectTask={select} onOpenDetail={inspect}
    onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const input = screen.getByRole("combobox");
  fireEvent.change(input, { target: { value: "wire" } });
  await waitFor(() => expect(document.querySelectorAll("mark")).toHaveLength(1));
  const allRow = screen.getByRole("treeitem");
  expect(allRow.textContent).toContain("Wire");
  expect(allRow.textContent).toContain("Running");
  expect(allRow.textContent).toContain("Relay");
  expect(allRow.textContent).toContain("2/5");
  expect(allRow.querySelector("img")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Tasks & results" }));
  await waitFor(() => expect(search).toHaveBeenLastCalledWith("wire", expect.any(AbortSignal), "task"));
  expect(screen.queryAllByRole("treeitem")).toHaveLength(0);
  await act(async () => finish({ results: [hit] }));
  const row = await screen.findByRole("treeitem");
  expect(row.getAttribute("aria-selected")).toBe("true");
  expect(row.textContent).toContain("Wire");
  expect(row.textContent).toContain("mo-010");
  expect(row.textContent).toContain("demo");
  expect(row.textContent).toContain("Running");
  expect(row.textContent).toContain("Relay");
  expect(row.textContent).toContain("2/5");
  expect(row.querySelector("mark")?.textContent).toBe("wire");
  expect(row.querySelector("img")).toBeNull();
  expect(screen.getByRole("button", { name: "Open detail for Wire" })).toBeTruthy();
  expect(document.querySelector(".list-panel-keyboard")?.textContent).toContain("Locate on canvas");
  fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
  expect(select).toHaveBeenCalledWith("mo-010");
  fireEvent.keyDown(input, { key: "Enter" });
  expect(inspect).toHaveBeenCalledWith("mo-010", ["mo-010"]);
});

it("keeps task results off-canvas unlocatable while unknown tasks and sources stay openable", async () => {
  const client = new HubClient({ baseUrl: "" });
  const select = vi.fn();
  const inspect = vi.fn();
  const local = buildTaskTreeRows([makeSnapshot("local", { title: "Wire" })], new Set());
  const hits = [
    { kind: "task" as const, id: "local", spaceId: "general", timestampMs: 1, snippet: "Local <mark>wire</mark>" },
    { kind: "task" as const, id: "remote", spaceId: "other", timestampMs: 2, snippet: "Remote <mark>wire</mark>" },
    { kind: "doc" as const, id: "space:other:memory", spaceId: "other", timestampMs: 3, snippet: "Doc <mark>wire</mark>" },
  ];
  vi.spyOn(client, "search").mockResolvedValue({ results: hits });
  render(<TaskListPanel rows={local} workers={[]} selectedTaskId={null} allExpanded={false}
    searchSession={{ clientRef: { current: client }, failSession: vi.fn() }}
    canvasTaskIds={new Set()}
    hasTreeRows={false} filterActive={false} onSelectTask={select} onOpenDetail={inspect}
    onToggleExpand={vi.fn()} onToggleExpandAll={vi.fn()} onClearFilters={vi.fn()} onClose={vi.fn()} />);
  const input = screen.getByRole("combobox");
  fireEvent.change(input, { target: { value: "wire" } });
  await waitFor(() => expect(screen.getAllByRole("treeitem")).toHaveLength(3));
  fireEvent.click(screen.getByRole("button", { name: "Tasks & results" }));
  await waitFor(() => expect(screen.getAllByRole("treeitem")).toHaveLength(2));
  const [known, unknown] = screen.getAllByRole("treeitem");
  expect(known.getAttribute("aria-selected")).toBe("true");
  expect(known.textContent).toContain("Local wire");
  expect(document.querySelector(".list-panel-keyboard")?.textContent).not.toContain("Locate on canvas");
  fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
  expect(select).not.toHaveBeenCalled();
  fireEvent.keyDown(input, { key: "Enter" });
  expect(inspect).toHaveBeenLastCalledWith("local", ["local", "remote"]);
  fireEvent.keyDown(input, { key: "ArrowDown" });
  expect(unknown.getAttribute("aria-selected")).toBe("true");
  expect(unknown.textContent).toContain("Archive status unknown");
  expect(unknown.querySelector("mark")?.textContent).toBe("wire");
  fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
  expect(select).not.toHaveBeenCalled();
  fireEvent.keyDown(input, { key: "Enter" });
  expect(inspect).toHaveBeenLastCalledWith("remote", ["local", "remote"]);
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
