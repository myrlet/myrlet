/**
 * Panel-level orchestration for Task Detail: the two tabs and their count, the
 * header view controls (JSON mode, workbench expansion), the state-driven CLI
 * chips, the copy confirmation on the Task ID, and the Overview reset on a new
 * selection. Each body has its own dedicated coverage in `taskDetailViews`;
 * Activity wiring lives in `taskDetailActivityWiring`.
 */

import "@testing-library/jest-dom/vitest";

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../../api/client";
import type {
  ProgressStep,
  SnapshotTaskSummary,
  TaskRecord,
  TaskStatus,
  TaskTreeResponse,
} from "../../api/types";
import { TaskDetailPanel } from "../../components/TaskDetailPanel";
import type { TaskDetailPanelProps } from "../../components/TaskDetailPanel";

interface RecordOptions {
  readonly status?: TaskStatus;
  readonly activityCount?: number;
  readonly progress?: ProgressStep[] | null;
  readonly title?: string;
}

function record(id: string, options: RecordOptions = {}): TaskRecord {
  return {
    id,
    rootTaskId: id,
    depth: 1,
    status: options.status ?? "queued",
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
    progress: options.progress ?? null,
    blockedBy: [],
    resultMarkdown: null,
    resultSha256: null,
    resultRecordedAtMs: null,
    harnessSummary: null,
    activityCount: options.activityCount ?? 0,
    run: null,
    subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    task: {
      clientRef: null,
      parentTaskId: null,
      sourceTaskId: null,
      dependencies: [],
      workspaceId: "general",
      tags: [],
      title: options.title ?? id,
      prompt: `Work on ${options.title ?? id}.`,
      input: null,
      expectedOutput: null,
      externalReferences: [],
      routing: {},
      execution: {},
      metadata: {},
    },
  };
}

function summary(task: TaskRecord): SnapshotTaskSummary {
  return {
    id: task.id,
    parentTaskId: null,
    rootTaskId: task.rootTaskId,
    depth: task.depth,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    workspaceId: task.task.workspaceId,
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
    progressSummary: null,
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
  vi.useRealTimers();
});

describe("TaskDetailPanel", () => {
  it("states that nothing is selected without a selected Task ID", () => {
    render(<TaskDetailPanel {...props({ selectedTaskId: null })} />);
    expect(screen.getByText("No Task selected")).toBeInTheDocument();
    expect(screen.queryByRole("tablist")).toBeNull();
  });

  it("keeps the Snapshot header while the full read is still loading", () => {
    const task = record("leaf", { title: "Run tests" });
    render(<TaskDetailPanel {...props({ summary: summary(task), loading: true })} />);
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
        {...props({ summary: summary(record("leaf")), onRetry })}
      />,
    );
    expect(screen.getByText("Details are not loaded.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /^load task$/i }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("renders exactly two tabs and names the Activity count", () => {
    const task = record("leaf", { activityCount: 7 });
    render(<TaskDetailPanel {...loaded(task)} />);

    const tablist = screen.getByRole("tablist", { name: /task detail sections/i });
    const tabs = within(tablist).getAllByRole("tab");
    expect(tabs).toHaveLength(2);
    expect(tabs.map((tab) => tab.textContent)).toEqual(["Overview", "Activity (7)"]);
    // The three removed tabs are gone.
    expect(screen.queryByRole("tab", { name: /tree & deps/i })).toBeNull();
    expect(screen.queryByRole("tab", { name: /claim & run/i })).toBeNull();
    expect(screen.queryByRole("tab", { name: /^json$/i })).toBeNull();
  });

  it("switches to Activity and marks the selected panel", () => {
    const task = record("leaf");
    render(<TaskDetailPanel {...loaded(task)} />);

    const overview = screen.getByRole("tab", { name: "Overview" });
    expect(overview).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tabpanel")).toHaveAttribute(
      "aria-labelledby",
      overview.getAttribute("id"),
    );

    const activityTab = screen.getByRole("tab", { name: /activity/i });
    fireEvent.click(activityTab);
    expect(activityTab).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("heading", { name: "Activity" })).toBeInTheDocument();
  });

  it("swaps the body for JSON with the header toggle and restores the tabs", () => {
    const task = record("leaf", { activityCount: 2 });
    const onCopyText = vi.fn();
    render(<TaskDetailPanel {...loaded(task, { onCopyText })} />);

    const jsonToggle = screen.getByRole("button", { name: "Show Task JSON" });
    expect(jsonToggle).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(jsonToggle);

    // The tabs are replaced by the JSON tree body.
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.getByLabelText("Task JSON")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /fold nested/i })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /expand all/i })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /copy json/i }));
    expect(onCopyText).toHaveBeenCalledWith("Task JSON", JSON.stringify(task, null, 2));

    // Toggling it off restores the two tabs on the previously active one.
    fireEvent.click(screen.getByRole("button", { name: "Hide Task JSON" }));
    expect(screen.getByRole("tablist")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Overview" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });

  it("renders both columns and hides the tab bar in expanded mode", () => {
    const task = record("leaf", { activityCount: 1 });
    const onToggleExpanded = vi.fn();
    render(
      <TaskDetailPanel {...loaded(task, { expanded: true, onToggleExpanded })} />,
    );

    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.getByLabelText("Activity column")).toBeInTheDocument();
    expect(screen.getByLabelText("Overview column")).toBeInTheDocument();
    // Both bodies are mounted at once.
    expect(screen.getByRole("heading", { name: "Activity" })).toBeInTheDocument();
    expect(screen.getByLabelText("Latest Harness progress")).toBeInTheDocument();

    // The header offers the collapse control instead of the expand one.
    const toggle = screen.getByRole("button", { name: "Collapse task detail" });
    fireEvent.click(toggle);
    expect(onToggleExpanded).toHaveBeenCalledTimes(1);
  });

  it("copies the state-driven CLI command instead of writing", () => {
    const dispatched = record("leaf", { status: "dispatched" });
    const onCopyText = vi.fn();
    const { rerender } = render(<TaskDetailPanel {...loaded(dispatched, { onCopyText })} />);

    const bar = screen.getByRole("group", { name: "Task CLI commands" });
    const cancel = within(bar).getByRole("button", { name: "Copy cancel command for leaf" });
    fireEvent.click(cancel);
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks cancel leaf");
    expect(within(bar).queryByRole("button", { name: /retry/i })).toBeNull();

    const cancelled = record("leaf", { status: "cancelled" });
    rerender(<TaskDetailPanel {...loaded(cancelled, { onCopyText })} />);
    const retry = screen.getByRole("button", { name: "Copy retry command for leaf" });
    fireEvent.click(retry);
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks retry leaf");
    expect(screen.queryByRole("button", { name: /cancel command/i })).toBeNull();
  });

  it("offers a held Task a cancel command and an Inspect-in-CLI hint", () => {
    const held = record("leaf", { status: "held" });
    const onCopyText = vi.fn();
    render(<TaskDetailPanel {...loaded(held, { onCopyText })} />);

    const bar = screen.getByRole("group", { name: "Task CLI commands" });
    fireEvent.click(within(bar).getByRole("button", { name: "Copy cancel command for leaf" }));
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks cancel leaf");

    const inspect = within(bar).getByRole("button", { name: "Copy inspect command for leaf" });
    expect(within(inspect).getByText("Inspect in CLI")).toBeInTheDocument();
    fireEvent.click(inspect);
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks show leaf");
    expect(screen.queryByRole("button", { name: /release/i })).toBeNull();
  });

  it("copies the Task ID and morphs the chip icon into a check for a moment", () => {
    vi.useFakeTimers();
    const onCopyText = vi.fn();
    render(<TaskDetailPanel {...loaded(record("leaf"), { onCopyText })} />);

    const chip = screen.getByRole("button", { name: "Copy Task ID" });
    expect(chip).not.toHaveAttribute("data-copied");
    fireEvent.click(chip);
    expect(onCopyText).toHaveBeenCalledWith("Task ID", "leaf");
    expect(chip).toHaveAttribute("data-copied", "true");
    expect(chip).toHaveAttribute("title", "Copied");

    // The confirmation is temporary; the chip returns to its copy affordance.
    act(() => {
      vi.advanceTimersByTime(1_500);
    });
    expect(chip).not.toHaveAttribute("data-copied");
  });

  it("selects an ancestor and closes from the header", () => {
    const parent = record("parent", { title: "Parent work" });
    const leaf = record("leaf", { title: "Leaf work" });
    leaf.task.parentTaskId = "parent";
    leaf.depth = 2;
    const tree: TaskTreeResponse = {
      rootTaskId: "parent",
      tasks: [parent, leaf],
      related: [],
      relatedTruncated: false,
      truncated: false,
    };
    const onSelectTask = vi.fn();
    const onClose = vi.fn();

    render(<TaskDetailPanel {...props({ task: leaf, tree, onSelectTask, onClose })} />);

    fireEvent.click(screen.getByTitle("Open Parent work (parent)"));
    expect(onSelectTask).toHaveBeenCalledWith("parent");

    fireEvent.click(screen.getByRole("button", { name: "Close task detail" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("reports an ancestor the bounded tree read did not contain as a root Task", () => {
    const leaf = record("leaf", { title: "Leaf work" });
    leaf.task.parentTaskId = "outside";
    render(
      <TaskDetailPanel
        {...props({
          task: leaf,
          tree: {
            rootTaskId: "outside",
            tasks: [leaf],
            related: [],
            relatedTruncated: false,
            truncated: true,
          },
        })}
      />,
    );
    expect(screen.getByText("Root Task")).toBeInTheDocument();
  });

  it("returns to Overview and leaves JSON mode when a different Task is selected", () => {
    const first = record("leaf", { title: "Run tests" });
    const { rerender } = render(<TaskDetailPanel {...loaded(first)} />);

    fireEvent.click(screen.getByRole("tab", { name: /activity/i }));
    fireEvent.click(screen.getByRole("button", { name: "Show Task JSON" }));
    expect(screen.queryByRole("tablist")).toBeNull();

    const second = record("other", { title: "Ship release" });
    rerender(<TaskDetailPanel {...loaded(second)} />);
    expect(screen.getByRole("tab", { name: "Overview" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByRole("heading", { name: "Ship release" })).toBeInTheDocument();
    expect(screen.getByRole("tablist")).toBeInTheDocument();
  });

  it("keeps the chosen tab when the same Task refreshes", () => {
    const task = record("leaf");
    const { rerender } = render(<TaskDetailPanel {...loaded(task)} />);

    fireEvent.click(screen.getByRole("tab", { name: /activity/i }));
    rerender(<TaskDetailPanel {...loaded({ ...task, updatedAtMs: task.updatedAtMs + 500 })} />);
    expect(screen.getByRole("tab", { name: /activity/i })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });

  it("keeps loaded content under a failure notice and dismisses only the notice", () => {
    const task = record("leaf", { title: "Leaf work" });
    const onRetry = vi.fn();
    const onDismissError = vi.fn();
    const { rerender } = render(<TaskDetailPanel {...loaded(task)} />);

    rerender(
      <TaskDetailPanel
        {...loaded(task, { error: "The Hub returned status 500.", onRetry, onDismissError })}
      />,
    );

    expect(screen.getByRole("alert", { name: /task load failed/i })).toBeInTheDocument();
    expect(screen.getByText("The Hub returned status 500.")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Leaf work" })).toBeInTheDocument();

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
