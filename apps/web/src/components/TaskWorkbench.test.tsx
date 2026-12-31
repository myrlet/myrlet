import { useState } from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { buildTaskRelationIndex } from "../model/taskRelations";
import type { TaskRecord } from "../api/types";
import type { WorkspaceHub } from "../state/workspaceHub";
import { useWorkspaceStore, type ReadingSession } from "../state/useWorkspaceStore";
import { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { emptyRoundStats, makeDeliverable, makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import { TaskWorkbench } from "./TaskWorkbench";

const empty = { current: null };
const copy = vi.fn();
const inspect = vi.fn();
function Harness({ tasks, pending, error, decisionQuestion, origin = "Topology" }: {
  tasks: TaskRecord[];
  pending?: string;
  error?: string;
  decisionQuestion?: string;
  origin?: ReadingSession["origin"];
}) {
  const [id, setId] = useState<string | null>(null);
  const nav = useWorkspaceNavigation(async (next) => setId(next));
  const hub = {
    connection: "connected",
    selectedTask: id === pending ? null : tasks.find((t) => t.id === id),
    detailLoading: id === pending && !error,
    tasks: tasks.map((t) =>
      makeSnapshot(t.id, { title: t.task.title, status: t.status, dependencies: t.task.dependencies }),
    ),
    workers: [makeWorker("online", { inventory: { slots: 2, capabilities: ["cpu"], executors: [] } })],
    selectedTree: null,
    detailError: error ?? null,
    clientRef: empty,
    snapshot: null,
  } as unknown as WorkspaceHub;
  return (
    <>
      <button
        onClick={() =>
          nav.open(
            tasks[0].id,
            origin,
            tasks.map((t) => t.id),
          )
        }
      >
        Open
      </button>
      {nav.reading && (
        <TaskWorkbench hub={hub} nav={nav} fallbackRef={empty} onCopyText={copy} onInspectWorkers={inspect} decisionQuestion={decisionQuestion} />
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
  it.each([
    ["live", "2", true],
    ["live", "-1", false],
    ["other", "2", false],
  ] as const)("applies an Activity link for task %s and round %s", (id, round, showRound) => {
    const original = window.location.href;
    try {
      window.history.replaceState(null, "", `?task=${id}&tab=activity&round=${round}`);
      const dialog = within(open(makeTaskRecord("live", { status: "idle" })));
      const name = id === "live" ? "Activity" : "Overview";
      expect(dialog.getByRole("tabpanel", { name })).toBeTruthy();
      expect(!!dialog.queryByRole("button", { name: "All rounds" })).toBe(showRound);
    } finally {
      window.history.replaceState(null, "", original);
    }
  });

  it("keeps one dialog, switches defaults per task, and restores focus", async () => {
    const dialog = open(makeTaskRecord("one", { status: "running" }), makeTaskRecord("two", { status: "finished" }));
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    expect(screen.getByRole("tabpanel", { name: "Activity" })).toBeTruthy();
    expect(screen.queryByText("Recent activity")).toBeNull();
    fireEvent.keyDown(dialog, { key: "j" });
    expect(screen.getByText("No deliverable was captured.")).toBeTruthy();
    expect(screen.getByText("2 / 2")).toBeTruthy();
    expect(dialog.querySelector(".bench-current-task")?.textContent).toBe("Finished · Task two");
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
  it("shares a matching recorded time but keeps different durations distinct", () => {
    const finished = (activeMs: number) => makeTaskRecord(`time-${activeMs}`, {
      status: "finished", createdAtMs: 1000, finishedAtMs: 91000,
      rounds: emptyRoundStats({ observed: 1, settled: 1, activeMs }),
    });
    const dialog = open(finished(90000), finished(60000));
    expect(screen.getByText("Active time & duration")).toBeTruthy();
    expect(screen.getAllByText("1m 30s")).toHaveLength(1);
    fireEvent.keyDown(dialog, { key: "j" });
    expect(screen.getByText("Active time").nextElementSibling?.textContent).toBe("1m");
    expect(screen.getByText("Duration").nextElementSibling?.textContent).toBe("1m 30s");
  });

  it("shows a failed native run without changing Finished or inferring an outcome for the next task", () => {
    const dialog = open(makeTaskRecord("broken", {
      status: "finished", activityCount: 2, rounds: emptyRoundStats({ observed: 1, settled: 1 }),
      run: { executorKind: "codex", model: null, sessionId: null, startedAtMs: 1, endedAtMs: 2, endOutcome: "failed" },
    }), makeTaskRecord("unknown", { status: "finished" }));
    expect(dialog.querySelector(".bench-facts")?.textContent).toMatch(/Finished.*Failed run/);
    expect(screen.getByText("No deliverable was captured.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "All activity" }));
    expect(screen.getByRole("tabpanel", { name: "Activity" })).toBeTruthy();
    fireEvent.keyDown(dialog, { key: "j" });
    expect(screen.queryByText("Failed run")).toBeNull();
  });

  it("keeps terminal diagnostics in Overview and tool logs in Activity", () => {
    const failed = makeTaskRecord("failed-record", {
      status: "failed",
      rounds: emptyRoundStats({ observed: 1, settled: 1 }),
      activityCount: 2,
    });
    const cancelled = makeTaskRecord("cancelled-record", {
      status: "cancelled",
      rounds: emptyRoundStats({ observed: 1, settled: 1 }),
      activityCount: 2,
    });
    const dialog = open(failed, cancelled);
    expect(screen.getByText("Failed without a captured deliverable.")).toBeTruthy();
    expect(screen.queryByRole("region", { name: "Execution record" })).toBeNull();
    expect(screen.getByRole("button", { name: "All activity" })).toBeTruthy();
    fireEvent.keyDown(dialog, { key: "j" });
    expect(screen.queryByRole("region", { name: "Execution record" })).toBeNull();
  });

  it("opens an Idle claim on Overview and keeps the selected view when it finishes", async () => {
    const idle = makeTaskRecord("live", {
      status: "idle", claimedWorkerId: "online", slotId: "slot-2", claimedAtMs: Date.now() - 600000,
      workerOnline: true, controlAvailable: true,
      run: { executorKind: "codex", model: "test-model", startedAtMs: 1, endedAtMs: null, sessionId: null },
      rounds: emptyRoundStats({ observed: 1, settled: 1, activeMs: 70000 }),
      deliverable: makeDeliverable({
        result: { markdown: "# Partial report", sha256: "a".repeat(64), recordedAtMs: 1 },
      }),
    });
    const view = render(<Harness tasks={[idle]} />);
    fireEvent.click(screen.getByText("Open"));
    expect(screen.getByRole("tabpanel", { name: "Overview" })).toBeTruthy();
    expect(screen.getAllByRole("tab").map(tab => tab.textContent)).toEqual(["Overview", "Activity"]);
    const context = within(screen.getByLabelText("Task context"));
    const identity = within(context.getByRole("heading", { level: 2 }).closest("header")!);
    expect(identity.getByText("Slot 2")).toBeTruthy();
    expect(identity.getByRole("img", { name: "Harness · Codex" })).toBeTruthy();
    expect(identity.getByRole("img", { name: "Model · test-model" })).toBeTruthy();
    expect(context.getAllByText("1m 10s").length).toBeGreaterThanOrEqual(1);
    expect(context.getByText(/^10m\b/)).toBeTruthy();
    expect(context.queryByRole("region", { name: "Round history" })).toBeNull();
    expect(await screen.findByText("Partial report")).toBeTruthy();
    const overview = screen.getByRole("tab", { name: "Overview" });
    expect(overview.getAttribute("aria-controls")).toBe(screen.getByRole("tabpanel", { name: "Overview" }).id);
    fireEvent.keyDown(overview, { key: "ArrowRight" });
    const activity = screen.getByRole("tab", { name: /Activity/ });
    expect(document.activeElement).toBe(activity);
    expect(activity.getAttribute("aria-controls")).toBe(screen.getByRole("tabpanel", { name: "Activity" }).id);
    view.rerender(<Harness tasks={[makeTaskRecord("live", { status: "finished" })]} />);
    expect(screen.getByRole("tabpanel", { name: "Activity" })).toBeTruthy();
  });
  it("retains the report and its reading position across visits to Activity", async () => {
    open(makeTaskRecord("report", {
      status: "finished",
      deliverable: makeDeliverable({ result: { markdown: "# Stable report", sha256: "a".repeat(64), recordedAtMs: 1 } }),
    }), makeTaskRecord("next", { status: "finished" }));
    const heading = await screen.findByText("Stable report");
    const reader = screen.getByRole("tabpanel", { name: "Overview" });
    const split = reader.closest<HTMLElement>(".bench-split")!;
    reader.scrollTop = 830;
    split.scrollTop = 320;
    fireEvent.click(screen.getByRole("tab", { name: "Activity" }));
    expect(screen.queryByRole("tabpanel", { name: "Overview" })).toBeNull();
    expect(split.scrollTop).toBe(0);
    fireEvent.click(screen.getByRole("tab", { name: "Overview" }));
    expect(screen.getByText("Stable report")).toBe(heading);
    expect(reader.scrollTop).toBe(830);
    expect(split.scrollTop).toBe(0);
    reader.style.overflowY = "visible";
    split.scrollTop = 320;
    fireEvent.click(screen.getByRole("tab", { name: "Activity" }));
    fireEvent.click(screen.getByRole("tab", { name: "Overview" }));
    expect(split.scrollTop).toBe(320);
    fireEvent.click(screen.getByRole("button", { name: "Next task" }));
    expect(screen.getByRole("tabpanel", { name: "Overview" }).scrollTop).toBe(0);
    expect(screen.queryByText("Stable report")).toBeNull();
  });
  it("returns to the same report block when the layout changes while reading a round", async () => {
    open(makeTaskRecord("wide", {
      status: "finished",
      deliverable: makeDeliverable({ result: { markdown: "# Chapter", sha256: "b".repeat(64), recordedAtMs: 1 } }),
    }));
    const heading = await screen.findByRole("heading", { name: "Chapter" });
    const reader = screen.getByRole("tabpanel", { name: "Overview" });
    const split = reader.closest<HTMLElement>(".bench-split")!;
    const header = reader.querySelector<HTMLElement>(".detail-section-head")!;
    reader.getBoundingClientRect = () => new DOMRect(0, 0, 800, 600);
    header.getBoundingClientRect = () => new DOMRect(0, 0, 800, 70);
    heading.getBoundingClientRect = () => new DOMRect(0, 90, 720, 30);
    reader.scrollTop = 400;
    fireEvent.click(screen.getByRole("tab", { name: "Activity" }));
    reader.style.overflowY = "visible";
    heading.getBoundingClientRect = () => new DOMRect(0, 890 - split.scrollTop, 300, 30);
    fireEvent.click(screen.getByRole("tab", { name: "Overview" }));
    expect(split.scrollTop).toBe(800);
    expect(heading.getBoundingClientRect().top - header.getBoundingClientRect().bottom).toBe(20);
  });
  it("follows a named blocker and returns to the source without a new overlay", () => {
    const dialog = open(
      makeTaskRecord("held", {
        status: "held",
        task: { dependencies: [{ taskId: "up", condition: "finished" as const }] },
        blockedBy: [{ taskId: "up", status: "running", condition: "finished" as const }],
      }),
      makeTaskRecord("up", { status: "running", task: { title: "Prepare release" } }),
    );
    const panel = screen.getByRole("tabpanel", { name: "Overview" });
    expect(screen.getByRole("tab", { name: "Overview", selected: true })).toBeTruthy();
    expect(screen.getAllByText("Prepare release")).toHaveLength(1);
    const blockers = within(panel).getByLabelText("Blocked by 1 upstream task");
    expect(screen.queryByText("No Activity captured yet.")).toBeNull();
    fireEvent.click(within(blockers).getByText("Prepare release"));
    expect(screen.getByRole("heading", { name: "Prepare release" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Back to previous task" }));
    expect(screen.getByText("Task held")).toBeTruthy();
    expect(screen.getByRole("dialog")).toBe(dialog);
  });
  it("holds the outgoing panes inert until the related task arrives", () => {
    const tasks = [makeTaskRecord("one", { task: { dependencies: [{ taskId: "two", condition: "finished" }] } }),
      makeTaskRecord("two", { status: "finished" })];
    const view = render(<Harness tasks={tasks} pending="two" />);
    fireEvent.click(screen.getByText("Open"));
    const dialog = screen.getByRole("dialog");
    const original = dialog.querySelector(".bench-split");
    const relation = dialog.querySelector<HTMLButtonElement>('[data-relation-id="two"]')!;
    relation.focus();
    fireEvent.click(relation);
    expect(document.activeElement).toBe(dialog);
    expect(dialog.querySelector(".bench-split[inert]")).toBe(original);
    expect(dialog.querySelector(".bench-modes[inert]")).toBeTruthy();
    expect(dialog.querySelector('[aria-label="Task actions"]')?.closest("[inert]")).toBeTruthy();
    expect(screen.getByLabelText("Back to previous task").closest("[inert]")).toBeNull();
    view.rerender(<Harness tasks={tasks} />);
    expect(screen.getByRole("dialog")).toBe(dialog);
    expect(screen.getByRole("heading", { name: "Task two" })).toBeTruthy();
    expect(dialog.querySelector(".bench-split[inert]")).toBeNull();
    expect(screen.getByRole("tab", { name: "Overview", selected: true })).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Back to previous task"));
    expect(document.activeElement?.getAttribute("data-relation-id")).toBe("two");
  });
  it("drops the previous view on a failed step without replacing the task dialog", () => {
    const tasks = [makeTaskRecord("one"), makeTaskRecord("two")];
    const view = render(<Harness tasks={tasks} pending="two" />);
    fireEvent.click(screen.getByText("Open"));
    const dialog = screen.getByRole("dialog");
    fireEvent.keyDown(dialog, { key: "j" });
    expect(dialog.querySelector(".bench-split[inert]")).toBeTruthy();
    view.rerender(<Harness tasks={tasks} pending="two" error="Read failed" />);
    expect(screen.getByRole("dialog")).toBe(dialog);
    expect(dialog.classList.contains("task-workbench")).toBe(true);
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(screen.queryByText("Task one")).toBeNull();
    expect(screen.queryByLabelText("Task actions")).toBeNull();
  });
  it("explains a cancelled blocker and keeps diagnostics available when changing views", () => {
    open(makeTaskRecord("held", {
      status: "held",
      task: { dependencies: [{ taskId: "cancelled", condition: "finished" as const }] },
      blockedBy: [{ taskId: "cancelled", status: "cancelled", condition: "finished" as const }],
    }));
    const panel = screen.getByRole("tabpanel", { name: "Overview" });
    expect(within(panel).getByText(/A cancelled prerequisite still blocks/)).toBeTruthy();
    const toggle = screen.getByRole("button", { name: "Task details" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(screen.getByRole("tab", { name: "Activity" }));
    expect(within(screen.getByLabelText("Task context")).getByText(/A cancelled prerequisite/)).toBeTruthy();
    expect(screen.getByText(/No Activity captured yet/)).toBeTruthy();
  });
  it("shows only real capability gaps and opens the worker view", () => {
    open(
      makeTaskRecord("waiting", {
        task: {
          routing: { requiredCapabilities: ["cpu", "gpu"] },
          prompt: "A complete prompt", input: { source: "feature" }, expectedOutput: "Release notes",
        },
      }),
    );
    const warning = screen.getByRole("region", { name: "Missing capability" });
    expect(warning.querySelector("[data-missing=true]")?.textContent).toContain("gpu");
    fireEvent.click(within(warning).getByText("Inspect workers"));
    expect(inspect).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByLabelText("Copy Task ID"));
    expect(copy).toHaveBeenCalledWith("Task ID", "waiting");
    expect(within(screen.getByLabelText("Task context")).getByText("cpu, gpu")).toBeTruthy();
    expect(screen.getByText("Instructions").closest("details")?.open).toBe(true);
    expect(screen.getByRole("tabpanel", { name: "Overview" })).toBeTruthy();
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(screen.getByRole("region", { name: "Expected output" }).textContent).toContain("Release notes");
    expect(screen.getByRole("region", { name: "Input" }).textContent).toContain("feature");
    fireEvent.click(screen.getByText("Copy"));
    expect(copy).toHaveBeenCalledWith("Task instructions", "A complete prompt");
    expect(screen.queryByText("Execution plan")).toBeNull();
  });
  it.each(["finished", "cancelled"] as const)("never animates a historical running step for %s", async (status) => {
    const dialog = open(
      makeTaskRecord("terminal", {
        status,
        cancelReason: "Stopped by owner",
        deliverable: makeDeliverable({
          result: { markdown: "# Final message\n\nStopped.", sha256: "a".repeat(64), recordedAtMs: 1 },
        }),
      }),
    );
    expect(dialog.querySelector('.trail-mark svg[data-status="running"], .bench-pace')).toBeNull();
    expect(await screen.findByText("Final message")).toBeTruthy();
    if (status === "cancelled") expect(screen.getByText("Stopped by owner")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^(retry|dispatch|release|cancel)$/i })).toBeNull();
  });
});

it("opens the live plan from Activity and removes stale step text when the worker goes offline", async () => {
  const task = makeTaskRecord("active", {
    status: "running", workerOnline: true, claimedWorkerId: "worker", executorKind: "codex",
    rounds: emptyRoundStats({ current: 3, observed: 3, settled: 2, knownSteps: 13, completedSteps: 11 }),
  });
  const client = { getTaskRound: vi.fn(async () => ({
    taskId: task.id, number: 3, endedAtMs: null, knownSteps: 4, completedSteps: 2,
    progress: [{ index: 3, status: "running", title: "Check release" }],
  })) } as unknown as HubClient;
  const show = (selected: TaskRecord) => (
    <TaskCardFactsProvider tasks={[]} graph={buildTaskRelationIndex([])} selected={selected}
      readingId={selected.id} workers={[]} client={client}>
      <Harness tasks={[selected]} />
    </TaskCardFactsProvider>
  );
  const view = render(show(task));
  fireEvent.click(screen.getByText("Open"));
  const label = "Open Round 3 plan · Check release";
  expect((await screen.findByRole("button", { name: label })).textContent).toContain("2/4 steps");
  expect(document.querySelector('.trail-mark svg[data-status="running"]')).toBeTruthy();
  view.rerender(show({ ...task, workerOnline: false }));
  expect(screen.queryByText("Check release")).toBeNull();
  view.rerender(show(task));
  fireEvent.click(await screen.findByRole("button", { name: label }));
  expect(document.activeElement).toBe(screen.getByRole("tab", { name: /Activity/, selected: true }));
  expect(client.getTaskRound).toHaveBeenCalledTimes(1);
  expect(screen.getByRole("region", { name: "Round 3 activity" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "All rounds" }));
  expect(screen.queryByRole("region", { name: "Round 3 activity" })).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("tab", { name: /Activity/, selected: true }));
});

it("keeps the last Idle plan accessible without treating it as live or counting earlier rounds", async () => {
  const task = makeTaskRecord("waiting", {
    status: "idle", workerOnline: true, claimedWorkerId: "worker",
    rounds: emptyRoundStats({ observed: 2, settled: 2, knownSteps: 8, completedSteps: 7 }),
  });
  const client = { getTaskRound: vi.fn(async () => ({
    taskId: task.id, number: 2, endedAtMs: 1000, reason: "idle", knownSteps: 5, completedSteps: 4,
    progress: [
      ...[1, 2, 3, 4].map(index => ({ index, status: "done", title: `Step ${index}` })),
      { index: 5, status: "running", title: "Request review" },
    ],
  })) } as unknown as HubClient;
  const show = (selected: TaskRecord) => (
    <TaskCardFactsProvider tasks={[]} graph={buildTaskRelationIndex([])} selected={selected}
      readingId={selected.id} workers={[]} client={client}>
      <Harness tasks={[selected]} />
    </TaskCardFactsProvider>
  );
  const view = render(show(task));
  fireEvent.click(screen.getByText("Open"));
  const plan = await screen.findByRole("button", { name: /Open Round 2 plan/ });
  expect(plan.textContent).toContain("4/5 steps");
  expect(screen.getAllByText("Request review")).toHaveLength(1);
  expect(screen.queryByText("Current plan")).toBeNull();
  expect(screen.getByRole("tab", { name: "Overview", selected: true })).toBeTruthy();
  fireEvent.click(plan);
  expect(document.activeElement).toBe(screen.getByRole("tab", { name: "Activity", selected: true }));
  view.rerender(show({ ...task, status: "running", updatedAtMs: task.updatedAtMs + 1,
    rounds: { ...task.rounds, current: 3, observed: 3 } }));
  expect(screen.queryByText("Request review")).toBeNull();
});

it("explains mixed dependency conditions without deriving readiness from the latest status", () => {
  const task = makeTaskRecord("waiting", {
    status: "held",
    task: { dependencies: [
      { taskId: "a", condition: "idle" }, { taskId: "b", condition: "finished" }, { taskId: "c", condition: "idle" },
    ] },
    blockedBy: [
      { taskId: "a", status: "idle", condition: "idle" },
      { taskId: "b", status: "running", condition: "finished" },
    ],
  });
  open(task, makeTaskRecord("a", { status: "idle" }), makeTaskRecord("b", { status: "running" }),
    makeTaskRecord("c", { status: "cancelled" }));
  const list = within(screen.getByRole("tabpanel", { name: "Overview" }));
  expect(list.getByText("Requires Idle round or finish").closest("button")?.dataset.relationId).toBe("a");
  expect(list.getByText("Requires Finish").closest("button")?.dataset.relationId).toBe("b");
  expect(list.queryByText(/must reach Finished|cancelled prerequisite/i)).toBeNull();
  expect(screen.getByText("Other upstream")).toBeTruthy();
});

it("opens a draft on its instructions and follows release without forcing a tab change", async () => {
  const draft = makeTaskRecord("nightly", { status: "draft", task: {
    prompt: "Check the changes",
  } });
  const view = render(<Harness tasks={[draft]} />);
  fireEvent.click(screen.getByText("Open"));
  expect(screen.getByRole("tab", { name: "Overview", selected: true })).toBeTruthy();
  expect(screen.getByText("Manual trigger")).toBeTruthy();
  expect(await screen.findByText("Check the changes")).toBeTruthy();
  view.rerender(<Harness tasks={[makeTaskRecord("nightly", { status: "queued", task: { prompt: "Check the changes" } })]} />);
  expect(screen.queryByText("Manual trigger")).toBeNull();
  expect(screen.getByRole("tab", { name: "Overview", selected: true })).toBeTruthy();
});

it("explains a blank manual draft without offering a task mutation", () => {
  open(makeTaskRecord("blank", { status: "draft", task: { prompt: "" } }));
  expect(screen.getByText("A prompt is needed before this draft can run.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /trigger/i })).toBeNull();
});

it("omits the stepper for a single Task", () => {
  open(makeTaskRecord("single"));
  expect(screen.queryByText("1 / 1")).toBeNull();
  expect(screen.queryByRole("button", { name: "Next task" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Previous task" })).toBeNull();
});

it("keeps Activity selected and offers useful content while the first event is pending", async () => {
  const task = makeTaskRecord("quiet", { status: "running", activityCount: 0, task: { prompt: "Inspect deployment notes" } });
  open(task);
  expect(screen.getByRole("tab", { name: "Activity", selected: true })).toBeTruthy();
  expect(screen.getByText("Inspect deployment notes")).toBeTruthy();
  expect(screen.queryByText("Active time")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "View instructions" }));
  expect(document.activeElement).toBe(screen.getByRole("tab", { name: "Overview", selected: true }));
  expect(await screen.findByText("Inspect deployment notes")).toBeTruthy();
});

it("offers a reported result before the prompt on a quiet live task", async () => {
  open(makeTaskRecord("quiet", { status: "running", task: { prompt: "Initial request" },
    deliverable: makeDeliverable({ result: { markdown: "# Findings", sha256: "a".repeat(64), recordedAtMs: 1 } }) }));
  expect(screen.queryByText("Initial request")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "View deliverables" }));
  expect(await screen.findByRole("heading", { name: "Findings" })).toBeTruthy();
});

it("shows non-default claim priority in the Task context", () => {
  const dialog = open(makeTaskRecord("urgent", { task: { priority: "high" } }));
  expect(dialog.querySelector(".bench-context .task-priority")?.textContent).toBe("↑ High");
});

it("keeps an Inbox decision question as a header line only for an Inbox origin", () => {
  render(<Harness tasks={[makeTaskRecord("question")]} origin="Inbox" decisionQuestion="Which branch should ship?" />);
  fireEvent.click(screen.getByText("Open"));
  const header = screen.getByRole("dialog", { name: "Task workbench" }).querySelector("header.bench-bar")!;
  expect(within(header as HTMLElement).getByText(/Which branch should ship\?/)).toBeTruthy();

  cleanup();
  useWorkspaceStore.getState().resetWorkspaceUi();
  render(<Harness tasks={[makeTaskRecord("outside")]} origin="Topology" decisionQuestion="Which branch should ship?" />);
  fireEvent.click(screen.getByText("Open"));
  const outsideHeader = screen.getByRole("dialog", { name: "Task workbench" }).querySelector("header.bench-bar")!;
  expect(within(outsideHeader as HTMLElement).queryByText(/Which branch should ship\?/)).toBeNull();
});

it("opens the All filter directly from an empty Overview", () => {
  open(makeTaskRecord("all-events", { status: "finished", activityCount: 2 }));
  fireEvent.click(screen.getByRole("button", { name: "All activity" }));
  expect(screen.getByRole("tab", { name: /Activity/, selected: true })).toBeTruthy();
  expect((screen.getByRole("combobox", { name: "Filter Activity" }) as HTMLSelectElement).value).toBe("all");
});

it("keeps long execution details values accessible and engine icons keyboard-focusable", () => {
  const sessionId = "01a2a71a-758f-7180-9bd6-a62a8b260e89";
  open(makeTaskRecord("long-fields", {
    status: "idle",
    claimedWorkerId: "online",
    slotId: "slot-1",
    workerOnline: true,
    controlAvailable: true,
    claimedAtMs: 1735020000000,
    task: {
      title: "CLI Parity 4/4: 补齐 update --handle、doc 历史版本查看、以及 download --archive",
      handle: "cli-quick-gaps",
      tags: ["role:dev"],
      execution: { preferredModel: "group/deepseek/deepseek-chat-v3-0324" },
      routing: { requiredCapabilities: ["engine:pi", "tool:web", "gpu:a100"] },
    },
    run: {
      executorKind: "pi",
      model: "group/deepseek/deepseek-chat-v3-0324",
      startedAtMs: 1735020060000,
      endedAtMs: null,
      sessionId,
    },
    rounds: emptyRoundStats({
      observed: 2,
      settled: 2,
      activeMs: 1362000,
      usage: {
        inputTokens: 81000,
        cacheReadTokens: 1200000,
        cacheWriteTokens: null,
        outputTokens: 6400,
        reasoningTokens: null,
      },
    }),
  }));
  const context = within(screen.getByLabelText("Task context"));
  expect(context.getByRole("button", { name: "Harness · Pi" })).toBeTruthy();
  expect(context.getByRole("button", { name: "Model · group/deepseek/deepseek-chat-v3-0324" })).toBeTruthy();
  expect(context.getByRole("region", { name: "Token usage" }).textContent).toContain("1.3M tok");
  const copySession = context.getByRole("button", { name: "Copy harness session ID" });
  expect(copySession.textContent).toContain(sessionId);
  fireEvent.click(copySession);
  expect(copy).toHaveBeenCalledWith("Harness session ID", sessionId);
  expect(context.getByText("group/deepseek/deepseek-chat-v3-0324")).toBeTruthy();
  expect(context.getByText("engine:pi, tool:web, gpu:a100")).toBeTruthy();
});

it("resizes the context track with keyboard and pointer without remounting the reader", () => {
  const dialog = open(makeTaskRecord("resize", { status: "finished" }));
  const divider = within(dialog).getByRole("separator", { name: "Resize task context" });
  const reader = within(dialog).getByRole("tabpanel", { name: "Overview" });
  const context = within(dialog).getByLabelText("Task context");
  vi.spyOn(context, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 300, 500));
  const track = () => divider.parentElement?.style.getPropertyValue("--context-width");
  fireEvent.keyDown(divider, { key: "ArrowRight" });
  expect(track()).toBe("316px");
  fireEvent.keyDown(divider, { key: "Home" });
  expect(track()).toBe("248px");
  fireEvent.keyDown(divider, { key: "Enter" });
  expect(track()).toBe("");
  divider.setPointerCapture = vi.fn();
  // jsdom does not implement PointerEvent in this suite.
  const pointer = (type: string, clientX: number) => fireEvent(divider,
    Object.assign(new MouseEvent(type, { bubbles: true, clientX }), { pointerId: 1, isPrimary: true }));
  pointer("pointermove", 420);
  expect(track()).toBe("");
  pointer("pointerdown", 430);
  pointer("pointermove", 480);
  expect(track()).toBe("350px");
  pointer("pointermove", 1100);
  pointer("pointerup", 1100);
  pointer("pointermove", 440);
  expect(track()).toBe("440px");
  fireEvent.doubleClick(divider);
  expect(track()).toBe("");
  expect(within(dialog).getByRole("tabpanel", { name: "Overview" })).toBe(reader);
});
