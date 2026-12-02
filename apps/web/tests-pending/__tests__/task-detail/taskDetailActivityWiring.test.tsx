/**
 * Task Detail's Activity wiring: the tab reads when it opens (and in workbench
 * mode, where both columns mount at once), re-reads the loaded range when a
 * hint for this Task arrives (including an item corrected at the same `seq`
 * with no count change), keeps the expanded row open, and surfaces a failed
 * read with a Retry that repeats the read instead of a write.
 *
 * The panel is rendered on its own with a real `HubClient`; only its two read
 * calls are stubbed, so the assertions are about the Activity path, not the
 * whole workspace.
 */

import "@testing-library/jest-dom/vitest";

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubApiError, HubClient } from "../../api/client";
import type {
  ActivityItem,
  SnapshotTaskSummary,
  TaskActivityResponse,
  TaskRecord,
  TaskReadResponse,
  TaskTreeResponse,
} from "../../api/types";
import { TaskDetailPanel } from "../../components/TaskDetailPanel";
import type { TaskDetailPanelProps } from "../../components/TaskDetailPanel";

/* ------------------------------- Fixtures ------------------------------- */

function record(overrides: Partial<TaskRecord> = {}): TaskRecord {
  return {
    id: "leaf",
    rootTaskId: "leaf",
    depth: 1,
    status: "dispatched",
    ownerWorkerId: null,
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_100,
    finishedAtMs: null,
    claimedWorkerId: "wkr_00000000000a",
    slotId: "slot-1",
    executorKind: "claude",
    claimedAtMs: 1_700_000_000_050,
    cancelState: null,
    cancelReason: null,
    progress: null,
    blockedBy: [],
    resultMarkdown: null,
    resultSha256: null,
    resultRecordedAtMs: null,
    harnessSummary: null,
    activityCount: 1,
    run: null,
    subtree: { total: 1, held: 0, queued: 0, dispatched: 1, finished: 0, cancelled: 0 },
    task: {
      clientRef: null,
      parentTaskId: null,
      sourceTaskId: null,
      dependencies: [],
      workspaceId: "general",
      tags: [],
      title: "Run tests",
      prompt: "Work on leaf.",
      input: null,
      expectedOutput: null,
      externalReferences: [],
      routing: {},
      execution: {},
      metadata: {},
    },
    ...overrides,
  };
}

function summaryOf(task: TaskRecord): SnapshotTaskSummary {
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

function treeOf(task: TaskRecord): TaskTreeResponse {
  return {
    rootTaskId: task.rootTaskId,
    tasks: [task],
    related: [],
    relatedTruncated: false,
    truncated: false,
  };
}

function page(items: ActivityItem[]): TaskActivityResponse {
  return { taskId: "leaf", items, nextSeq: null, truncated: false };
}

const runningTool: ActivityItem = {
  seq: 1,
  kind: "toolCall",
  name: "Bash",
  input: "cargo test",
  status: "running",
};
const completedTool: ActivityItem = {
  seq: 1,
  kind: "toolCall",
  name: "Bash",
  input: "cargo test",
  output: "ok. 42 passed",
  status: "completed",
};

const noop = (): void => undefined;

function props(
  task: TaskRecord,
  overrides: Partial<TaskDetailPanelProps> = {},
): TaskDetailPanelProps {
  return {
    selectedTaskId: task.id,
    summary: summaryOf(task),
    task,
    tree: treeOf(task),
    loading: false,
    error: null,
    onClose: noop,
    onSelectTask: noop,
    onCopyText: vi.fn(),
    onRetry: noop,
    onDismissError: noop,
    clientRef: { current: null as HubClient | null },
    ...overrides,
  };
}

/**
 * Render the panel and open its Activity tab. Activity responses are queued
 * before the tab's first read, so the first request already has its answer.
 */
async function openPanel(
  task: TaskRecord,
  options: {
    overrides?: Partial<TaskDetailPanelProps>;
    /** Activity answers in order; the last one repeats when the queue empties. */
    pages?: (ActivityItem[] | Error)[];
  } = {},
) {
  const client = new HubClient({ baseUrl: "", token: "{{SECRET_panel-activity}}" });
  vi.spyOn(client, "getTask").mockResolvedValue({
    task,
    summary: null,
    related: [],
    relatedTruncated: false,
  } satisfies TaskReadResponse);
  vi.spyOn(client, "getTaskTree").mockResolvedValue(treeOf(task));
  const getActivity = vi.spyOn(client, "getTaskActivity");
  const answers = options.pages ?? [[]];
  for (const [index, answer] of answers.entries()) {
    if (answer instanceof Error) {
      getActivity.mockRejectedValueOnce(answer);
    } else {
      getActivity.mockResolvedValueOnce(page(answer));
    }
    // Keep the queue's last answer for any further read.
    if (index === answers.length - 1) {
      if (!(answer instanceof Error)) {
        getActivity.mockResolvedValue(page(answer));
      }
    }
  }
  const clientRef = { current: client as HubClient | null };
  const merged = props(task, { clientRef, ...options.overrides });
  // Workbench mode starts its Activity read on mount, so the first render is
  // flushed inside act like every later flush.
  let rendered!: ReturnType<typeof render>;
  await act(async () => {
    rendered = render(<TaskDetailPanel {...merged} />);
  });
  /** Re-render, flushing the Activity read a new hint starts. */
  const rerenderWith = async (
    overrides: Partial<TaskDetailPanelProps> = {},
  ): Promise<void> => {
    await act(async () => {
      rendered.rerender(<TaskDetailPanel {...props(task, { clientRef, ...overrides })} />);
    });
  };
  // Workbench mode mounts both columns at once; otherwise the tab opens it.
  if (options.overrides?.expanded !== true) {
    await act(async () => {
      fireEvent.click(screen.getByRole("tab", { name: /^activity/i }));
    });
  }
  return { ...rendered, rerenderWith, client, clientRef, getActivity, task };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("TaskDetailPanel Activity wiring", () => {
  it("reads the first page when the Activity tab opens", async () => {
    const { getActivity } = await openPanel(record(), { pages: [[runningTool]] });

    await act(async () => {});
    expect(getActivity.mock.calls[0]).toEqual(["leaf", null, 100]);
    expect(await screen.findByRole("button", { name: /bash/i })).toBeInTheDocument();
  });

  it("re-reads on a hint naming this Task and ignores one for another Task", async () => {
    const task = record();
    const { getActivity, rerenderWith } = await openPanel(task, {
      pages: [[runningTool], [completedTool]],
    });

    await act(async () => {});
    await screen.findByRole("button", { name: /bash/i });
    // Expand the row first: the refresh must not collapse it.
    fireEvent.click(screen.getByRole("button", { name: /bash/i }));
    const readsBefore = getActivity.mock.calls.length;

    await rerenderWith({ activityHint: { taskId: "other", revision: 1 } });
    expect(getActivity.mock.calls.length).toBe(readsBefore);

    await rerenderWith({ activityHint: { taskId: task.id, revision: 2 } });
    await waitFor(() => expect(screen.getByText("ok. 42 passed")).toBeInTheDocument());
    expect(getActivity.mock.calls.length).toBe(readsBefore + 1);
    // The refreshed row kept the expansion the reader chose.
    expect(screen.getByRole("button", { name: /bash/i })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    await act(async () => {});
  });

  it("keeps the expanded row, its focus, and the list scroll across a refresh", async () => {
    const task = record();
    task.activityCount = 2;
    const items: ActivityItem[] = [
      { seq: 0, kind: "prompt", text: "startup" },
      runningTool,
    ];
    const { rerenderWith } = await openPanel(task, {
      pages: [items, [items[0], completedTool]],
    });

    await act(async () => {});
    fireEvent.click(await screen.findByRole("button", { name: /bash/i }));
    const body = document.getElementById("activity-item-1") as HTMLElement;
    const copyInput = within(body).getByTitle("Copy tool input") as HTMLButtonElement;
    copyInput.focus();

    const list = screen.getByRole("list", { name: /activity timeline/i });
    list.scrollTop = 120;

    await rerenderWith({ activityHint: { taskId: task.id, revision: 4 } });

    await waitFor(() => expect(screen.getByText("ok. 42 passed")).toBeInTheDocument());
    // The same item (`seq`) is still expanded; focus and scroll stay where they were.
    expect(screen.getByRole("button", { name: /bash/i })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(document.activeElement).toBe(
      within(document.getElementById("activity-item-1") as HTMLElement).getByTitle(
        "Copy tool input",
      ),
    );
    expect(screen.getByRole("list", { name: /activity timeline/i }).scrollTop).toBe(120);
  });

  it("reads Activity without a tab when the workbench renders both columns", async () => {
    const { rerenderWith } = await openPanel(record(), {
      pages: [[completedTool]],
      overrides: { expanded: true, onToggleExpanded: noop },
    });

    // The tab bar is gone, but the Activity column read its first page.
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /bash/i })).toBeInTheDocument(),
    );
    expect(screen.queryByRole("tablist")).toBeNull();

    // Leaving workbench mode falls back to the Overview tab; Activity is not
    // read again until its tab is opened.
    await rerenderWith({ expanded: false });
    await act(async () => {});
    expect(screen.getByRole("tablist")).toBeInTheDocument();
  });

  it("surfaces a failed read and Retries the read, never a Task command", async () => {
    const task = record();
    const onCopyText = vi.fn();
    const { getActivity } = await openPanel(task, {
      overrides: { onCopyText },
      pages: [new HubApiError(503, "Unavailable", "The Hub is restarting."), [completedTool]],
    });

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("The Hub is restarting.");
    const readsAfterFailure = getActivity.mock.calls.length;

    fireEvent.click(within(alert).getByRole("button", { name: /^retry$/i }));

    // The recovered read renders the corrected call; the row stays compact.
    await waitFor(() => expect(screen.getByText("Completed")).toBeInTheDocument());
    expect(screen.queryByRole("alert")).toBeNull();
    expect(getActivity.mock.calls.length).toBe(readsAfterFailure + 1);
    // The failed read repeated the same read, addressed to the same Task.
    expect(getActivity.mock.calls[readsAfterFailure]).toEqual(["leaf", null, 100]);
    // Activity copy uses the existing clipboard feedback; no other command ran.
    fireEvent.click(screen.getByRole("button", { name: /bash/i }));
    expect(screen.getByText("ok. 42 passed")).toBeInTheDocument();
    fireEvent.click(screen.getByTitle("Copy tool output"));
    expect(onCopyText).toHaveBeenCalledWith("tool Bash output", "ok. 42 passed");
    // Let the recovered read settle inside act before cleanup.
    await act(async () => {});
  });
});
