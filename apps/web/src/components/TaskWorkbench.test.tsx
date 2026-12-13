import { useState } from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { TaskRecord } from "../api/types";
import type { WorkspaceHub } from "../state/workspaceHub";
import { useWorkspaceStore } from "../state/useWorkspaceStore";
import { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { makeDeliverable, makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import { TaskWorkbench } from "./TaskWorkbench";

const empty = { current: null };
const copy = vi.fn();
const inspect = vi.fn();
function Harness({ tasks }: { tasks: TaskRecord[] }) {
  const [id, setId] = useState<string | null>(null);
  const nav = useWorkspaceNavigation(async (next) => setId(next));
  const hub = {
    connection: "connected",
    selectedTask: tasks.find((t) => t.id === id),
    tasks: tasks.map((t) =>
      makeSnapshot(t.id, { title: t.task.title, status: t.status, dependencies: t.task.dependencies }),
    ),
    workers: [makeWorker("online", { inventory: { slots: 2, capabilities: ["cpu"], executors: [] } })],
    selectedTree: null,
    detailError: null,
    clientRef: empty,
    snapshot: null,
  } as unknown as WorkspaceHub;
  return (
    <>
      <button
        onClick={() =>
          nav.open(
            tasks[0].id,
            "Topology",
            tasks.map((t) => t.id),
          )
        }
      >
        Open
      </button>
      {nav.reading && (
        <TaskWorkbench hub={hub} nav={nav} fallbackRef={empty} onCopyText={copy} onInspectWorkers={inspect} />
      )}
    </>
  );
}
function open(...tasks: TaskRecord[]) {
  render(<Harness tasks={tasks} />);
  const opener = screen.getByText("Open");
  opener.focus();
  fireEvent.click(opener);
  return screen.getByRole("dialog", { name: "Task workbench" });
}
afterEach(() => {
  cleanup();
  useWorkspaceStore.getState().resetWorkspaceUi();
  vi.clearAllMocks();
});

describe("Floating workbench", () => {
  it("keeps one dialog, switches defaults per task, and restores focus", async () => {
    const dialog = open(makeTaskRecord("one"), makeTaskRecord("two", { status: "finished" }));
    expect(screen.getByRole("tabpanel", { name: "Activity" })).toBeTruthy();
    expect(screen.queryByText("Recent activity")).toBeNull();
    fireEvent.keyDown(dialog, { key: "j" });
    expect(screen.getByText("No result or artifacts yet.")).toBeTruthy();
    expect(screen.getByText("2 / 2")).toBeTruthy();
    expect(screen.queryByRole("tab", {name:"JSON"})).toBeNull();
    fireEvent.click(screen.getByRole("button", {name:"Task actions"}));
    fireEvent.click(screen.getByRole("menuitem", {name:"Inspect raw JSON"}));
    fireEvent.click(screen.getByText("Fold nested"));
    fireEvent.click(screen.getByText("Expand all"));
    fireEvent.click(screen.getByText("Copy JSON"));
    expect(JSON.parse(copy.mock.calls[0][1]).id).toBe("two");
    fireEvent.keyDown(screen.getByRole("dialog", {name:"Raw JSON"}),{key:"Escape"});
    fireEvent.keyDown(dialog, { key: "k" });
    expect(screen.getByText("1 / 2")).toBeTruthy();
    expect(screen.getByRole("dialog")).toBe(dialog);
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByText("Open")));
  });
  it("follows a named blocker and returns to the source without a new overlay", () => {
    const dialog = open(
      makeTaskRecord("held", {
        status: "held",
        task: { dependencies: ["up"] },
        blockedBy: [{ taskId: "up", status: "dispatched" }],
      }),
      makeTaskRecord("up", { status: "dispatched", task: { title: "Prepare release" } }),
    );
    fireEvent.click(within(screen.getByLabelText("Blocked by 1 upstream task")).getByText("Prepare release"));
    expect(screen.getByRole("heading", { name: "Prepare release" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Back to previous task" }));
    expect(screen.getByText("Task held")).toBeTruthy();
    expect(screen.getByRole("dialog")).toBe(dialog);
  });
  it("shows only real capability gaps and opens the worker view", () => {
    open(
      makeTaskRecord("waiting", {
        task: { routing: { requiredCapabilities: ["cpu", "gpu"] }, prompt: "A complete prompt" },
      }),
    );
    const warning = screen.getByRole("region", { name: "Missing capability" });
    expect(warning.querySelector("[data-missing=true]")?.textContent).toContain("gpu");
    fireEvent.click(within(warning).getByText("Inspect workers"));
    expect(inspect).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByLabelText("Copy Task ID"));
    expect(copy).toHaveBeenCalledWith("Task ID", "waiting");
    fireEvent.click(screen.getByText("View prompt"));
    fireEvent.click(screen.getByText("Copy"));
    expect(copy).toHaveBeenCalledWith("Task instructions", "A complete prompt");
    expect(screen.queryByText("Execution plan")).toBeNull();
  });
  it.each(["finished", "cancelled"] as const)("never animates a historical running step for %s", async (status) => {
    const dialog = open(
      makeTaskRecord("terminal", {
        status,
        cancelReason: "Stopped by owner",
        progress: [{ index: 1, title: "Run checks", estimateMin: 4, status: "running", startedAtMs: 1 }],
        deliverable: makeDeliverable({ summary: "Final message" }),
      }),
    );
    expect(screen.getByText("Run checks")).toBeTruthy();
    expect(dialog.querySelector(".overview-plan-running, .bench-pace")).toBeNull();
    expect(await screen.findByText("Final message")).toBeTruthy();
    if (status === "cancelled") expect(screen.getByText("Stopped by owner")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^(retry|dispatch|release|cancel)$/i })).toBeNull();
  });
});
