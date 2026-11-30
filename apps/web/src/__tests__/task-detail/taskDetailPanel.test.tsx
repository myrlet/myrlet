/**
 * Panel-level orchestration for Task Detail: the four tabs, the Overview reset
 * on a new selection, header actions, and the failure notice while a Task is
 * already loaded. The tab bodies have their own tests in `taskDetailViews`.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../../api/client";
import type {
  ProgressSummary,
  SnapshotTaskSummary,
  TaskRecord,
  TaskTreeResponse,
} from "../../api/types";
import { TaskDetailPanel } from "../../components/TaskDetailPanel";
import type { TaskDetailPanelProps } from "../../components/TaskDetailPanel";

function record(id: string, title = id): TaskRecord {
  return {
    id,
    rootTaskId: id,
    depth: 1,
    status: "queued",
    ownerWorkerId: null,
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_100,
    finishedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    claimedAtMs: null,
    cancelState: null,
    cancelReason: null,
    progress: null,
    blockedBy: [],
    resultMarkdown: null,
    resultSha256: null,
    resultRecordedAtMs: null,
    harnessSummary: null,
    activityCount: 0,
    run: null,
    subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    task: {
      clientRef: null,
      parentTaskId: null,
      sourceTaskId: null,
      dependencies: [],
      category: "general",
      tags: [],
      title,
      prompt: `Work on ${title}.`,
      input: null,
      expectedOutput: null,
      externalReferences: [],
      routing: {},
      execution: {},
      metadata: {},
    },
  };
}

function summary(
  task: TaskRecord,
  progressSummary: ProgressSummary | null = null,
): SnapshotTaskSummary {
  return {
    id: task.id,
    parentTaskId: null,
    rootTaskId: task.rootTaskId,
    depth: task.depth,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    category: task.task.category,
    title: task.task.title,
    status: task.status,
    ownerWorkerId: task.ownerWorkerId,
    createdAtMs: task.createdAtMs,
    updatedAtMs: task.updatedAtMs,
    finishedAtMs: task.finishedAtMs,
    claimedWorkerId: task.claimedWorkerId,
    slotId: task.slotId,
    executorKind: task.executorKind,
    cancelState: task.cancelState,
    progressSummary,
    activityCount: task.activityCount,
    subtree: task.subtree,
  };
}

/** A session client that never receives a request in these panel tests. */
const idleClientRef = { current: null as HubClient | null };

function props(overrides: Partial<TaskDetailPanelProps> = {}): TaskDetailPanelProps {
  return {
    selectedTaskId: "leaf",
    summary: null,
    task: null,
    tree: null,
    loading: false,
    error: null,
    onClose: vi.fn(),
    onSelectTask: vi.fn(),
    onCopyText: vi.fn(),
    onRetry: vi.fn(),
    onDismissError: vi.fn(),
    clientRef: idleClientRef,
    ...overrides,
  };
}

function loaded(
  task: TaskRecord,
  overrides: Partial<TaskDetailPanelProps> = {},
): TaskDetailPanelProps {
  const read: TaskTreeResponse = {
    rootTaskId: task.rootTaskId,
    tasks: [task],
    related: [],
    relatedTruncated: false,
    truncated: false,
  };
  return props({ selectedTaskId: task.id, task, tree: read, summary: summary(task), ...overrides });
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("TaskDetailPanel", () => {
  it("states that nothing is selected without a selected Task ID", () => {
    render(<TaskDetailPanel {...props({ selectedTaskId: null })} />);
    expect(screen.getByText("No Task selected")).toBeInTheDocument();
    expect(screen.queryByRole("tablist")).toBeNull();
  });

  it("keeps the Snapshot header while the full read is still loading", () => {
    const task = record("leaf", "Run tests");
    render(
      <TaskDetailPanel
        {...props({ summary: summary(task), loading: true })}
      />,
    );
    expect(screen.getByRole("heading", { name: "Run tests" })).toBeInTheDocument();
    // The header's loading marker and the body's placeholder both speak.
    expect(screen.getAllByRole("status").map((node) => node.textContent)).toEqual([
      "Loading…",
      "Loading Task…",
    ]);
    expect(screen.queryByText("No Task selected")).toBeNull();
    expect(screen.queryByRole("tablist")).toBeNull();
  });

  it("offers a load action when the read is idle and failed without a message", () => {
    const onRetry = vi.fn();
    render(
      <TaskDetailPanel
        {...props({ summary: summary(record("leaf", "Run tests")), onRetry })}
      />,
    );
    expect(screen.getByText("Details are not loaded.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /^load task$/i }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("switches between the five tabs and exposes the selected panel", () => {
    const task = record("leaf", "Run tests");
    render(<TaskDetailPanel {...loaded(task)} />);

    const tabs = within(screen.getByRole("tablist", { name: /task detail sections/i }));
    expect(tabs.getAllByRole("tab")).toHaveLength(5);
    expect(screen.getByRole("tab", { name: "Overview" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByRole("tabpanel")).toHaveAttribute(
      "aria-labelledby",
      "detail-tab-overview",
    );

    fireEvent.click(screen.getByRole("tab", { name: "Tree & Deps" }));
    expect(screen.getByRole("tab", { name: "Tree & Deps" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByRole("heading", { name: "Source Task" })).toBeInTheDocument();
    expect(screen.getByRole("tabpanel")).toHaveAttribute("aria-labelledby", "detail-tab-tree");

    fireEvent.click(screen.getByRole("tab", { name: "Claim & Run" }));
    expect(screen.getByRole("heading", { name: "Claim" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Activity" }));
    expect(screen.getByRole("heading", { name: "Activity" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "JSON" }));
    expect(screen.getByRole("heading", { name: "Task JSON" })).toBeInTheDocument();
    expect(screen.getByLabelText("Task JSON")).toBeInTheDocument();
  });

  it("renders Snapshot Progress when the Task record has its real wire shape", () => {
    const task = record("leaf", "Run tests");
    task.status = "dispatched";
    task.claimedWorkerId = "wkr_00000000000a";
    task.slotId = "slot-1";
    task.executorKind = "claude";
    task.claimedAtMs = 1_700_000_000_050;
    task.progress = [
      { index: 1, title: "Compile the workspace", status: "running", startedAtMs: 1_700_000_000_060 },
    ];
    expect(task).toHaveProperty("progress");

    const snapshotSummary: ProgressSummary = {
      resolvedSteps: 0,
      totalSteps: 1,
      percentage: 0,
      estimatedRemainingMs: 90_000,
    };
    render(
      <TaskDetailPanel
        {...loaded(task, { summary: summary(task, snapshotSummary) })}
      />,
    );

    const overview = screen.getByLabelText("Latest Harness progress");
    // The Overview reads the steps from the Task record and the counts/estimate
    // from the Snapshot summary; it never invents either from the other.
    expect(overview).toHaveTextContent("Compile the workspace");
    expect(overview).toHaveTextContent("0/1 · 0%");
    expect(overview).toHaveTextContent("Est. 1m 30s");

    fireEvent.click(screen.getByRole("tab", { name: "Claim & Run" }));
    expect(screen.getByRole("heading", { name: "Run record" })).toBeInTheDocument();
    // The full step list lives on Claim & Run too, with the Harness times; the
    // report-level counts and estimate stay on the Overview card only.
    expect(screen.getByText(/Start /)).toBeInTheDocument();
    expect(screen.queryByText(/Estimated remaining:/)).toBeNull();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("copies the state-driven CLI command instead of writing", () => {
    const dispatched = record("leaf", "Run tests");
    dispatched.status = "dispatched";
    const onCopyText = vi.fn();
    const { rerender } = render(<TaskDetailPanel {...loaded(dispatched, { onCopyText })} />);

    const bar = screen.getByRole("group", { name: "Task CLI commands" });
    const cancel = within(bar).getByRole("button", { name: "Copy cancel command for leaf" });
    fireEvent.click(cancel);
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks cancel leaf");
    // A dispatched Task has no retry verb on this row.
    expect(within(bar).queryByRole("button", { name: /retry/i })).toBeNull();

    const cancelled = record("leaf", "Run tests");
    cancelled.status = "cancelled";
    rerender(<TaskDetailPanel {...loaded(cancelled, { onCopyText })} />);
    const retry = screen.getByRole("button", { name: "Copy retry command for leaf" });
    fireEvent.click(retry);
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks retry leaf");
    expect(screen.queryByRole("button", { name: /cancel command/i })).toBeNull();
  });

  it("offers a held Task a cancel command and an Inspect-in-CLI hint", () => {
    const held = record("leaf", "Run tests");
    held.status = "held";
    const onCopyText = vi.fn();
    render(<TaskDetailPanel {...loaded(held, { onCopyText })} />);

    const bar = screen.getByRole("group", { name: "Task CLI commands" });
    fireEvent.click(within(bar).getByRole("button", { name: "Copy cancel command for leaf" }));
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks cancel leaf");

    // Dependency release is an edit; the row copies an inspect command instead.
    const inspect = within(bar).getByRole("button", { name: "Copy inspect command for leaf" });
    expect(within(inspect).getByText("Inspect in CLI")).toBeInTheDocument();
    fireEvent.click(inspect);
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks show leaf");
    expect(screen.queryByRole("button", { name: /release/i })).toBeNull();
  });

  it("returns to Overview when a different Task is selected", () => {
    const first = record("leaf", "Run tests");
    const { rerender } = render(<TaskDetailPanel {...loaded(first)} />);

    fireEvent.click(screen.getByRole("tab", { name: "JSON" }));
    expect(screen.getByRole("tab", { name: "JSON" })).toHaveAttribute("aria-selected", "true");

    const second = record("other", "Ship release");
    rerender(<TaskDetailPanel {...loaded(second)} />);
    expect(screen.getByRole("tab", { name: "Overview" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByRole("heading", { name: "Ship release" })).toBeInTheDocument();
  });

  it("keeps the chosen tab when the same Task refreshes", () => {
    const task = record("leaf", "Run tests");
    const { rerender } = render(<TaskDetailPanel {...loaded(task)} />);

    fireEvent.click(screen.getByRole("tab", { name: "Claim & Run" }));
    rerender(<TaskDetailPanel {...loaded({ ...task, updatedAtMs: task.updatedAtMs + 500 })} />);
    expect(screen.getByRole("tab", { name: "Claim & Run" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });

  it("copies the Task ID, selects an ancestor, and closes from the header", () => {
    const parent = record("parent", "Parent work");
    const leaf = record("leaf", "Leaf work");
    leaf.task.parentTaskId = "parent";
    leaf.depth = 2;
    const tree: TaskTreeResponse = {
      rootTaskId: "parent",
      tasks: [parent, leaf],
      related: [],
      relatedTruncated: false,
      truncated: false,
    };
    const onCopyText = vi.fn();
    const onSelectTask = vi.fn();
    const onClose = vi.fn();

    render(
      <TaskDetailPanel
        {...props({ task: leaf, tree, onCopyText, onSelectTask, onClose })}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Copy Task ID" }));
    expect(onCopyText).toHaveBeenCalledWith("Task ID", "leaf");

    fireEvent.click(screen.getByTitle("Open Parent work (parent)"));
    expect(onSelectTask).toHaveBeenCalledWith("parent");

    fireEvent.click(screen.getByRole("button", { name: "Close task detail" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("reports an ancestor the bounded tree read did not contain as a root Task", () => {
    const leaf = record("leaf", "Leaf work");
    leaf.task.parentTaskId = "outside";
    render(
      <TaskDetailPanel
        {...props({
          task: leaf,
          tree: { rootTaskId: "outside", tasks: [leaf], related: [], relatedTruncated: false, truncated: true },
        })}
      />,
    );
    // The breadcrumb states only relationships the read returned.
    expect(screen.getByText("Root Task")).toBeInTheDocument();
  });

  it("keeps loaded content under a failure notice and dismisses only the notice", () => {
    const task = record("leaf", "Leaf work");
    const onRetry = vi.fn();
    const onDismissError = vi.fn();
    const { rerender } = render(<TaskDetailPanel {...loaded(task)} />);

    rerender(
      <TaskDetailPanel
        {...loaded(task, {
          error: "The Hub returned status 500.",
          onRetry,
          onDismissError,
        })}
      />,
    );

    expect(screen.getByRole("alert", { name: /task load failed/i })).toBeInTheDocument();
    expect(screen.getByText("The Hub returned status 500.")).toBeInTheDocument();
    // The last known Task stays visible behind the notice.
    expect(screen.getByRole("heading", { name: "Leaf work" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Timestamps" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /^retry$/i }));
    expect(onRetry).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "Dismiss load failure" }));
    expect(onDismissError).toHaveBeenCalledTimes(1);
  });

  it("marks a retry as busy so it cannot be fired twice", () => {
    const task = record("leaf");
    render(
      <TaskDetailPanel
        {...loaded(task, { error: "The Hub returned status 500.", loading: true })}
      />,
    );
    const retry = screen.getByRole("button", { name: /retrying/i });
    expect(retry).toBeDisabled();
    expect(retry).toHaveAttribute("aria-busy", "true");
  });
});
