/**
 * Dedicated coverage for the split Task Detail views: the Overview (mini
 * stepper, blocked callout, Harness Summary, 2×2 grid with the Worker link,
 * inline relations, clamped Prompt), the Activity (telemetry bar, search and
 * filters, tool rows), and the collapsible JSON tree.
 *
 * Each view is rendered on its own with narrow props, so a fact missing from
 * one view is asserted in isolation rather than through the whole workspace.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  ActivityItem,
  BlockingDependency,
  ProgressStep,
  ProgressSummary,
  RelatedTaskSummary,
  RunRecord,
  TaskRecord,
  TaskStatus,
  TaskTreeResponse,
} from "../../api/types";
import { ActivityTabView } from "../../components/taskDetail/ActivityTabView";
import { JsonViewer } from "../../components/taskDetail/JsonViewer";
import { OverviewView } from "../../components/taskDetail/OverviewView";
import type { TaskActivityState } from "../../state/useTaskActivity";

/* --------------------------------------------------------------------- */
/* Fixtures                                                               */
/* --------------------------------------------------------------------- */

/** The architecture's three-step example, in index order. */
function progressSteps(): ProgressStep[] {
  return [
    { index: 1, title: "Build Worker", status: "done", estimateMin: 10, startedAtMs: 1_000, endedAtMs: 4_000 },
    {
      index: 2,
      title: "Run tests",
      status: "running",
      detail: "Checking reconnect",
      startedAtMs: 4_000,
      estimateMin: 5,
    },
    { index: 3, title: "Review results", status: "pending", estimateMin: 2 },
  ];
}

function progressSummary(overrides: Partial<ProgressSummary> = {}): ProgressSummary {
  return {
    resolvedSteps: 1,
    totalSteps: 3,
    percentage: 33,
    ...overrides,
  };
}

interface RecordOptions {
  readonly parentTaskId?: string | null;
  readonly depth?: number;
  readonly createdAtMs?: number;
  readonly title?: string;
  readonly claimedWorkerId?: string | null;
  readonly slotId?: string | null;
  readonly executorKind?: TaskRecord["executorKind"];
  readonly claimedAtMs?: number | null;
  readonly progress?: ProgressStep[] | null;
  readonly resultMarkdown?: string | null;
  readonly harnessSummary?: string | null;
  readonly status?: TaskStatus;
  readonly blockedBy?: BlockingDependency[];
  readonly activityCount?: number;
  readonly run?: RunRecord | null;
  readonly cancelState?: TaskRecord["cancelState"];
  readonly cancelReason?: string | null;
}

function record(id: string, options: RecordOptions = {}): TaskRecord {
  return {
    id,
    rootTaskId: "root",
    depth: options.depth ?? 1,
    status: options.status ?? "queued",
    ownerWorkerId: null,
    createdAtMs: options.createdAtMs ?? 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_100,
    finishedAtMs: null,
    claimedWorkerId: options.claimedWorkerId ?? null,
    slotId: options.slotId ?? null,
    executorKind: options.executorKind ?? null,
    claimedAtMs: options.claimedAtMs ?? null,
    cancelState: options.cancelState ?? null,
    cancelReason: options.cancelReason ?? null,
    progress: options.progress ?? null,
    blockedBy: options.blockedBy ?? [],
    resultMarkdown: options.resultMarkdown ?? null,
    resultSha256: null,
    resultRecordedAtMs: options.resultMarkdown == null ? null : 1_700_000_000_200,
    harnessSummary: options.harnessSummary ?? null,
    activityCount: options.activityCount ?? 0,
    run: options.run ?? null,
    subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    task: {
      clientRef: null,
      parentTaskId: options.parentTaskId ?? null,
      sourceTaskId: null,
      dependencies: [],
      workspaceId: "general",
      tags: [],
      title: options.title ?? id,
      prompt: `Work on ${id}.`,
      input: null,
      expectedOutput: null,
      externalReferences: [],
      routing: {},
      execution: {},
      metadata: {},
    },
  };
}

function tree(tasks: TaskRecord[], related: RelatedTaskSummary[] = []): TaskTreeResponse {
  return { rootTaskId: "root", tasks, related, relatedTruncated: false, truncated: false };
}

const noop = (): void => undefined;

function overview(
  task: TaskRecord,
  overrides: Partial<Parameters<typeof OverviewView>[0]> = {},
) {
  return (
    <OverviewView
      task={task}
      progressSummary={null}
      tree={null}
      onCopyText={noop}
      onOpenReader={noop}
      {...overrides}
    />
  );
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

/* --------------------------------------------------------------------- */
/* Overview — mini stepper                                                */
/* --------------------------------------------------------------------- */

describe("OverviewView mini stepper", () => {
  it("states an unreported Progress and an accepted empty plan distinctly", () => {
    const { rerender } = render(overview(record("leaf")));
    const stepper = screen.getByLabelText("Latest Harness progress");
    expect(stepper).toHaveTextContent("No Harness Progress reported yet.");
    expect(stepper).toHaveAttribute("data-empty", "true");

    rerender(overview(record("leaf", { progress: [] })));
    expect(screen.getByLabelText("Latest Harness progress")).toHaveTextContent(
      "The Harness reported an empty plan.",
    );
  });

  it("draws one node per step with its status, the active step, and its duration", () => {
    const task = record("leaf", { status: "dispatched", progress: progressSteps() });
    render(overview(task, { progressSummary: progressSummary() }));

    const stepper = screen.getByLabelText("Latest Harness progress");
    const nodes = stepper.querySelectorAll<HTMLElement>(".overview-stepper-node");
    expect(Array.from(nodes).map((node) => node.getAttribute("data-status"))).toEqual([
      "done",
      "running",
      "pending",
    ]);
    // The running step is the active one; the finished step's own start/end
    // stamps would be the duration only if it were active.
    expect(stepper).toHaveTextContent("Step 2");
    expect(stepper).toHaveTextContent("Run tests");
    // No `endedAtMs` on the running step means no duration is guessed.
    expect(stepper.querySelector(".overview-stepper-duration")).toBeNull();
    expect(stepper).toHaveTextContent("1/3 · 33%");
  });

  it("states the Harness-reported duration only when both step times exist", () => {
    const task = record("leaf", {
      progress: [
        { index: 1, title: "Done step", status: "done", estimateMin: 1, startedAtMs: 1_000, endedAtMs: 4_000 },
      ],
    });
    render(overview(task));
    expect(screen.getByLabelText("Latest Harness progress")).toHaveTextContent("3s");
  });

  it("marks a blocked step so it reads as amber, not running", () => {
    const task = record("leaf", {
      progress: [
        { index: 1, title: "Waiting", status: "blocked", estimateMin: 1 },
        { index: 2, title: "Later", status: "pending", estimateMin: 1 },
      ],
    });
    render(overview(task));
    const nodes = document.querySelectorAll<HTMLElement>(".overview-stepper-node");
    expect(nodes[0].getAttribute("data-status")).toBe("blocked");
    expect(screen.getByLabelText("Latest Harness progress")).toHaveTextContent("Step 1");
  });
});

/* --------------------------------------------------------------------- */
/* Overview — blocked callout                                             */
/* --------------------------------------------------------------------- */

describe("OverviewView blocked callout", () => {
  it("lists unresolved prerequisites in attention order and opens one", () => {
    const task = record("leaf", {
      status: "held",
      blockedBy: [
        { taskId: "task-blocked-c", status: "held" },
        { taskId: "task-running-a", status: "dispatched" },
        { taskId: "task-queued-b", status: "queued" },
      ],
    });
    const onSelectTask = vi.fn();
    render(overview(task, { onSelectTask }));

    const section = screen.getByLabelText("Blocking dependencies");
    expect(within(section).getByText("3 prerequisites unfinished")).toBeInTheDocument();
    const ordered = Array.from(section.querySelectorAll(".dep-card-main")).map((node) =>
      node.getAttribute("aria-label"),
    );
    expect(ordered).toEqual([
      "Open blocking Task task-running-a",
      "Open blocking Task task-queued-b",
      "Open blocking Task task-blocked-c",
    ]);

    fireEvent.click(within(section).getByRole("button", { name: "Open blocking Task task-queued-b" }));
    expect(onSelectTask).toHaveBeenCalledWith("task-queued-b");
  });

  it("shows the callout for unfinished blockers even when not held", () => {
    const task = record("leaf", {
      status: "queued",
      blockedBy: [{ taskId: "dep-1", status: "queued" }],
    });
    render(overview(task));
    expect(screen.getByLabelText("Blocking dependencies")).toHaveTextContent(
      "1 prerequisite unfinished",
    );
  });

  it("says so when a held Task records no blocking dependency", () => {
    render(overview(record("leaf", { status: "held" })));
    expect(screen.getByLabelText("Blocking dependencies")).toHaveTextContent(
      "No blocking dependency is recorded for this Held Task.",
    );
    expect(document.querySelectorAll(".dep-card")).toHaveLength(0);
  });
});

/* --------------------------------------------------------------------- */
/* Overview — Harness Summary                                             */
/* --------------------------------------------------------------------- */

describe("OverviewView Harness Summary", () => {
  it("shows the summary only without a Result and lets it expand and collapse", () => {
    const task = record("leaf", { harnessSummary: "I looked at the build and it compiled." });
    const { rerender } = render(overview(task));
    const section = screen.getByLabelText("Harness Summary");
    expect(section).toHaveTextContent("I looked at the build and it compiled.");
    // Collapsed by default.
    expect(section.querySelector(".summary-box")).toHaveAttribute("data-clamp", "true");

    const expand = within(section).getByRole("button", { name: /^expand$/i });
    fireEvent.click(expand);
    expect(section.querySelector(".summary-box")).not.toHaveAttribute("data-clamp");
    expect(within(section).getByRole("button", { name: /^collapse$/i })).toBeInTheDocument();

    // A Result always wins over the Summary.
    rerender(
      overview({ ...task, resultMarkdown: "# Result\n\nA real result." }),
    );
    expect(screen.queryByLabelText("Harness Summary")).toBeNull();
    expect(screen.getByLabelText("Task result")).toBeInTheDocument();
  });

  it("copies the complete summary Markdown verbatim", () => {
    const onCopyText = vi.fn();
    render(overview(record("leaf", { harnessSummary: "summary text" }), { onCopyText }));
    fireEvent.click(
      within(screen.getByLabelText("Harness Summary")).getByRole("button", { name: /copy/i }),
    );
    expect(onCopyText).toHaveBeenCalledWith("Harness summary", "summary text");
  });
});

/* --------------------------------------------------------------------- */
/* Overview — metadata grid and Worker link                              */
/* --------------------------------------------------------------------- */

describe("OverviewView metadata grid", () => {
  it("states absent facts with the existing empty wording", () => {
    render(overview(record("leaf")));
    const grid = document.querySelector<HTMLElement>(".meta-grid-2x2")!;
    expect(within(grid).getByText("— (unclaimed)")).toBeInTheDocument();
    expect(within(grid).getByText("— (no owner)")).toBeInTheDocument();
    expect(grid).toHaveTextContent("Worker");
    expect(grid).toHaveTextContent("Workspace");
    expect(grid).toHaveTextContent("Owner");
    expect(grid).toHaveTextContent("Updated");
  });

  it("uses the Worker's display name and opens the Workers surface", () => {
    const task = record("leaf", { claimedWorkerId: "wkr_00000000000a" });
    const onOpenWorker = vi.fn();
    const workerLabels = new Map([["wkr_00000000000a", "Builder mac-mini"]]);
    render(overview(task, { onOpenWorker, workerLabels }));

    const grid = document.querySelector<HTMLElement>(".meta-grid-2x2")!;
    // The display name (not the raw id) is what the reader sees.
    const link = within(grid).getByRole("button", { name: "Builder mac-mini" });
    expect(grid).not.toHaveTextContent("wkr_00000000000a");
    expect(link).toHaveAttribute("title", "wkr_00000000000a — open Workers");

    fireEvent.click(link);
    expect(onOpenWorker).toHaveBeenCalledWith("wkr_00000000000a");
  });
});

/* --------------------------------------------------------------------- */
/* Overview — relations                                                  */
/* --------------------------------------------------------------------- */

describe("OverviewView relations", () => {
  it("renders no Relations section when nothing relates and the tree is absent", () => {
    render(overview(record("leaf")));
    expect(screen.queryByLabelText("Relations")).toBeNull();
  });

  it("renders only the subsections with rows and opens each row", () => {
    const parent = record("parent", { title: "Parent work" });
    const leaf = record("leaf", { parentTaskId: "parent", depth: 2, title: "Leaf work" });
    leaf.task.dependencies = ["dep"];
    const subtask = record("sub", { parentTaskId: "leaf", depth: 3, title: "Sub work" });
    const read = tree([parent, leaf, subtask, record("dep", { title: "Dependency work" })]);
    const onSelectTask = vi.fn();
    render(overview(leaf, { tree: read, onSelectTask }));

    const relations = screen.getByLabelText("Relations");
    // Parent, upstream, and subtasks have rows; downstream does not.
    const groupTitles = Array.from(
      relations.querySelectorAll(".detail-relation-title"),
    ).map((node) => node.textContent);
    expect(groupTitles).toEqual(["Parent", "Upstream dependencies", "Subtasks"]);

    fireEvent.click(
      within(relations).getByRole("button", { name: "Open parent Task parent" }),
    );
    expect(onSelectTask).toHaveBeenCalledWith("parent");
    fireEvent.click(
      within(relations).getByRole("button", { name: "Open subtasks Task sub" }),
    );
    expect(onSelectTask).toHaveBeenCalledWith("sub");
    // Upstream dependency rows keep their real title.
    expect(within(relations).getByText("Dependency work")).toBeInTheDocument();
  });

  it("lists a cross-workspace related Task resolved by the bounded read", () => {
    const leaf = record("leaf");
    leaf.task.dependencies = ["other-workspace"];
    const read: TaskTreeResponse = {
      rootTaskId: "root",
      tasks: [leaf],
      related: [
        {
          id: "other-workspace",
          parentTaskId: null,
          depth: 1,
          dependencies: [],
          blockedBy: [],
          title: "A Task from elsewhere",
          status: "finished",
        },
      ],
      relatedTruncated: false,
      truncated: false,
    };
    const onSelectTask = vi.fn();
    render(overview(leaf, { tree: read, onSelectTask }));

    const relations = screen.getByLabelText("Relations");
    expect(within(relations).getByText("A Task from elsewhere")).toBeInTheDocument();
    fireEvent.click(
      within(relations).getByRole("button", { name: "Open upstream dependencies Task other-workspace" }),
    );
    expect(onSelectTask).toHaveBeenCalledWith("other-workspace");
  });
});

/* --------------------------------------------------------------------- */
/* Overview — Prompt                                                      */
/* --------------------------------------------------------------------- */

describe("OverviewView Prompt", () => {
  it("clamps the prompt to two lines and toggles More / Less", () => {
    render(overview(record("leaf")));
    const prompt = screen.getByLabelText("Prompt");
    expect(prompt.querySelector(".prompt-box")).toHaveAttribute("data-clamp", "true");
    expect(within(prompt).getByText("Work on leaf.")).toBeInTheDocument();

    const more = within(prompt).getByRole("button", { name: /^more$/i });
    fireEvent.click(more);
    expect(prompt.querySelector(".prompt-box")).not.toHaveAttribute("data-clamp");
    expect(within(prompt).getByRole("button", { name: /^less$/i })).toBeInTheDocument();
  });

  it("copies the Prompt verbatim", () => {
    const onCopyText = vi.fn();
    render(overview(record("leaf"), { onCopyText }));
    fireEvent.click(within(screen.getByLabelText("Prompt")).getByTitle("Copy Prompt"));
    expect(onCopyText).toHaveBeenCalledWith("Prompt", "Work on leaf.");
  });
});

/* --------------------------------------------------------------------- */
/* Activity — run telemetry                                               */
/* --------------------------------------------------------------------- */

function activityState(
  items: readonly ActivityItem[],
  overrides: Partial<TaskActivityState> = {},
): TaskActivityState {
  return {
    items,
    loading: false,
    loadingMore: false,
    error: null,
    hasMore: false,
    loadMore: async () => undefined,
    retry: async () => undefined,
    awaitingFirstPage: false,
    ...overrides,
  };
}

function activityItem(overrides: Partial<ActivityItem> & { seq: number }): ActivityItem {
  return { kind: "message", ...overrides };
}

const copy = (): void => undefined;

describe("ActivityTabView run telemetry", () => {
  it("states that no claim or run record exists in one line", () => {
    render(
      <ActivityTabView task={record("leaf")} activity={activityState([])} onCopyText={copy} />,
    );
    const telemetry = screen.getByLabelText("Run telemetry");
    expect(telemetry).toHaveAttribute("data-empty", "true");
    expect(telemetry).toHaveTextContent(/No claim or run record/);
  });

  it("summarizes the run and reveals Model, Session ID, and Claimed At", () => {
    const task = record("leaf", {
      status: "dispatched",
      claimedWorkerId: "wkr_00000000000a",
      slotId: "slot-1",
      executorKind: "claude",
      claimedAtMs: 1_700_000_000_000,
      run: {
        executorKind: "claude",
        model: "claude-sonnet-5-5",
        sessionId: "sess_abc",
        startedAtMs: 1_700_000_000_000,
        endedAtMs: 1_700_000_095_000,
        usage: {
          inputTokens: 1200,
          outputTokens: 340,
          cacheReadTokens: 0,
          cacheWriteTokens: 0,
          reasoningTokens: null,
        },
      },
    });
    render(
      <ActivityTabView task={task} activity={activityState([])} onCopyText={copy} />,
    );

    const telemetry = screen.getByLabelText("Run telemetry");
    const bar = within(telemetry).getByText("RUN").closest(".run-telemetry-bar") as HTMLElement;
    expect(bar).toHaveTextContent("Claude Code");
    expect(bar).toHaveTextContent("1,540");
    expect(bar).toHaveTextContent("1m 35s");
    expect(bar).toHaveTextContent("slot-1");

    const toggle = within(telemetry).getByRole("button", { name: /details/i });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    const details = document.getElementById("run-telemetry-details") as HTMLElement;
    expect(details).toHaveTextContent("claude-sonnet-5-5");
    expect(details).toHaveTextContent("sess_abc");
    expect(details).toHaveTextContent("Claimed At");
  });

  it("keeps an uncertain cancellation visible in the details reveal", () => {
    const task = record("leaf", {
      claimedWorkerId: "wkr_00000000000a",
      status: "cancelled",
      cancelState: "uncertain",
      cancelReason: "Worker disconnected mid-cancel.",
    });
    render(
      <ActivityTabView task={task} activity={activityState([])} onCopyText={copy} />,
    );
    fireEvent.click(screen.getByRole("button", { name: /details/i }));
    expect(screen.getByLabelText("Run telemetry")).toHaveTextContent("Cancel uncertain");
    expect(screen.getByLabelText("Run telemetry")).toHaveTextContent(
      "Worker disconnected mid-cancel.",
    );
  });
});

/* --------------------------------------------------------------------- */
/* Activity — timeline, search, and filters                              */
/* --------------------------------------------------------------------- */

describe("ActivityTabView timeline", () => {
  it("states that no Activity was captured", () => {
    render(
      <ActivityTabView task={record("leaf")} activity={activityState([])} onCopyText={copy} />,
    );
    expect(screen.getByText(/No Activity captured/)).toBeInTheDocument();
    expect(screen.queryByRole("list", { name: /activity timeline/i })).toBeNull();
  });

  it("states Loading Activity on the first paint of a tab with captured items", () => {
    const task = record("leaf", { activityCount: 4 });
    render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([], { awaitingFirstPage: true })}
      />,
    );
    expect(screen.getByText("Loading Activity…")).toBeInTheDocument();
    expect(screen.queryByText(/No Activity captured/)).toBeNull();
  });

  it("renders prompt and message items inline and tool calls as compact rows with icons", () => {
    const task = record("leaf", { activityCount: 3 });
    render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([
          activityItem({ seq: 0, kind: "prompt", text: "You are working on task leaf." }),
          activityItem({ seq: 1, kind: "message", text: "Reading the build files." }),
          activityItem({
            seq: 2,
            kind: "toolCall",
            name: "Read",
            input: '{"path":"src/lib.rs"}',
            output: "fn main() {}",
            isError: false,
            status: "completed",
          }),
        ])}
      />,
    );

    const list = screen.getByRole("list", { name: /activity timeline/i });
    const rows = within(list).getAllByRole("listitem");
    expect(rows.map((row) => row.getAttribute("data-kind"))).toEqual([
      "prompt",
      "message",
      "toolCall",
    ]);
    expect(within(list).getByText("You are working on task leaf.")).toBeInTheDocument();
    expect(within(list).getByText("Read")).toBeInTheDocument();
    // The tool row is compact: the one-line input hint is shown, the full
    // output is not rendered until the row is expanded.
    expect(within(list).getByText('{"path":"src/lib.rs"}')).toBeInTheDocument();
    expect(within(list).queryByText("fn main() {}")).toBeNull();
    expect(screen.getByText("3 captured")).toBeInTheDocument();
  });

  it("draws a red left border and a reported-error label on an error row", () => {
    const task = record("leaf", { activityCount: 1 });
    render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([
          activityItem({
            seq: 4,
            kind: "toolCall",
            name: "Bash",
            output: "exit 1",
            isError: true,
            status: "completed",
          }),
        ])}
      />,
    );
    const row = document.querySelector('.activity-row[data-error="true"]');
    expect(row).not.toBeNull();
    const badge = screen.getByText("Reported error");
    expect(badge.getAttribute("title")).toMatch(/not a Task verdict/i);
    expect(screen.queryByText(/failed/i)).toBeNull();
  });

  it("filters by the local search over text and tool name", () => {
    const task = record("leaf", { activityCount: 3 });
    render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([
          activityItem({ seq: 1, kind: "message", text: "Reading the build files." }),
          activityItem({
            seq: 2,
            kind: "toolCall",
            name: "Bash",
            input: "cargo test",
            status: "completed",
          }),
          activityItem({
            seq: 3,
            kind: "toolCall",
            name: "Read",
            input: '{"path":"src/lib.rs"}',
            status: "completed",
          }),
        ])}
      />,
    );

    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    fireEvent.change(search, { target: { value: "cargo" } });
    let rows = document.querySelectorAll(".activity-row");
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toContain("Bash");

    // A tool name matches too, regardless of case.
    fireEvent.change(search, { target: { value: "read" } });
    rows = document.querySelectorAll(".activity-row");
    expect(rows).toHaveLength(2);
    expect(Array.from(rows).map((row) => row.textContent)).toEqual([
      expect.stringContaining("Reading the build files."),
      expect.stringContaining("Read"),
    ]);

    fireEvent.change(search, { target: { value: "nothing-matches" } });
    expect(screen.getByText(/No Activity matches/)).toBeInTheDocument();
  });

  it("combines the Errors-only filter with the search and shows the error count", () => {
    const task = record("leaf", { activityCount: 3 });
    render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([
          activityItem({ seq: 1, kind: "message", text: "Reading the build files." }),
          activityItem({
            seq: 2,
            kind: "toolCall",
            name: "Bash",
            output: "exit 1",
            isError: true,
            status: "completed",
          }),
          activityItem({
            seq: 3,
            kind: "toolCall",
            name: "Read",
            input: '{"path":"src/lib.rs"}',
            status: "completed",
          }),
        ])}
      />,
    );

    const filterRow = screen.getByRole("group", { name: /filter activity/i });
    expect(
      within(filterRow).getByRole("button", { name: /errors only/i }),
    ).toHaveTextContent("1");
    fireEvent.click(within(filterRow).getByRole("button", { name: /errors only/i }));
    let rows = document.querySelectorAll(".activity-row");
    expect(rows).toHaveLength(1);
    expect(rows[0].querySelector(".activity-seq")?.textContent).toBe("2");

    // The search narrows within the error set, not around it.
    fireEvent.change(screen.getByRole("searchbox", { name: "Search Activity" }), {
      target: { value: "read" },
    });
    expect(screen.getByText(/No Activity matches/)).toBeInTheDocument();

    fireEvent.click(within(filterRow).getByRole("button", { name: /^all$/i }));
    expect(document.querySelectorAll(".activity-row")).toHaveLength(2);
  });

  it("expands a tool row into complete input and output with copy actions", () => {
    const task = record("leaf", { activityCount: 1 });
    const onCopyText = vi.fn();
    const hugeOutput = `${"x".repeat(2000)}\nlast line`;
    render(
      <ActivityTabView
        task={task}
        onCopyText={onCopyText}
        activity={activityState([
          activityItem({
            seq: 7,
            kind: "toolCall",
            name: "Bash",
            input: "cargo test --workspace",
            output: hugeOutput,
            status: "completed",
          }),
        ])}
      />,
    );

    const toggle = screen.getByRole("button", { name: /bash/i });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(toggle.getAttribute("aria-controls")).toBe("activity-item-7");
    expect(document.getElementById("activity-item-7")).toBeNull();

    fireEvent.click(toggle);
    const body = document.getElementById("activity-item-7") as HTMLElement;
    const values = Array.from(body.querySelectorAll(".activity-io-value")).map(
      (node) => node.textContent,
    );
    expect(values).toEqual(["cargo test --workspace", hugeOutput]);

    fireEvent.click(within(body).getByTitle("Copy tool output"));
    expect(onCopyText).toHaveBeenCalledWith("tool Bash output", hugeOutput);
    fireEvent.click(within(body).getByTitle("Copy tool input"));
    expect(onCopyText).toHaveBeenCalledWith("tool Bash input", "cargo test --workspace");
  });

  it("keeps an expanded tool row open when the same seq is corrected in place", () => {
    const task = record("leaf", { activityCount: 1 });
    const running = activityState([
      activityItem({
        seq: 3,
        kind: "toolCall",
        name: "Bash",
        input: "cargo test",
        status: "running",
      }),
    ]);
    const { rerender } = render(
      <ActivityTabView task={task} activity={running} onCopyText={copy} />,
    );
    fireEvent.click(screen.getByRole("button", { name: /bash/i }));
    expect(document.getElementById("activity-item-3")).toHaveTextContent("No output yet");

    rerender(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([
          activityItem({
            seq: 3,
            kind: "toolCall",
            name: "Bash",
            input: "cargo test",
            output: "ok. 42 passed",
            status: "completed",
          }),
        ])}
      />,
    );
    expect(screen.getByRole("button", { name: /bash/i })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(document.getElementById("activity-item-3")).toHaveTextContent("ok. 42 passed");
  });

  it("offers Load more only while the Hub reports another page", () => {
    const task = record("leaf", { activityCount: 250 });
    const loadMore = vi.fn(async () => undefined);
    const { rerender } = render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([activityItem({ seq: 0, kind: "prompt", text: "p" })], {
          hasMore: true,
          loadMore,
        })}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: /load more activity/i }));
    expect(loadMore).toHaveBeenCalledTimes(1);

    rerender(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([activityItem({ seq: 0, kind: "prompt", text: "p" })])}
      />,
    );
    expect(screen.queryByRole("button", { name: /load more activity/i })).toBeNull();
  });

  it("reports a load failure with a retry and keeps what was already read", () => {
    const task = record("leaf", { activityCount: 5 });
    const retry = vi.fn(async () => undefined);
    render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([activityItem({ seq: 0, kind: "prompt", text: "startup" })], {
          error: "The Hub is restarting.",
          retry,
        })}
      />,
    );

    expect(screen.getByRole("alert")).toHaveTextContent("The Hub is restarting.");
    expect(screen.getByText("startup")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /^retry$/i }));
    expect(retry).toHaveBeenCalledTimes(1);
  });
});

/* --------------------------------------------------------------------- */
/* JSON                                                                   */
/* --------------------------------------------------------------------- */

describe("JsonViewer", () => {
  const taskJson = { id: "t1", nested: { a: 1, b: [true, null] } };

  it("renders the record as a highlighted tree", () => {
    render(<JsonViewer value={taskJson} onCopyText={vi.fn()} />);
    const viewer = screen.getByLabelText("Task JSON tree");
    expect(viewer.querySelector(".json-key")?.textContent).toBe('"id"');
    expect(viewer.querySelector(".json-string")?.textContent).toBe('"t1"');
    expect(viewer.querySelector(".json-literal")?.textContent).toBe("true");
  });

  it("folds nested branches, expands them again, and copies the full JSON", () => {
    const onCopyText = vi.fn();
    render(<JsonViewer value={taskJson} onCopyText={onCopyText} />);
    const viewer = screen.getByLabelText("Task JSON tree");
    expect(viewer).toHaveTextContent('"nested"');
    expect(viewer).toHaveTextContent('"a"');

    fireEvent.click(screen.getByRole("button", { name: /fold nested/i }));
    // The nested object collapses to a one-line summary.
    expect(viewer).toHaveTextContent("2 keys");
    expect(viewer).not.toHaveTextContent('"a"');

    fireEvent.click(screen.getByRole("button", { name: /expand all/i }));
    expect(viewer).toHaveTextContent('"a"');

    fireEvent.click(screen.getByRole("button", { name: /copy json/i }));
    expect(onCopyText).toHaveBeenCalledWith("Task JSON", JSON.stringify(taskJson, null, 2));
  });

  it("folds and unfolds a single branch from its own control", () => {
    const onCopyText = vi.fn();
    render(<JsonViewer value={taskJson} onCopyText={onCopyText} />);
    const viewer = screen.getByLabelText("Task JSON tree");
    const foldButtons = viewer.querySelectorAll<HTMLButtonElement>(".json-fold");
    // The root, the nested object, and its `b` array.
    expect(foldButtons).toHaveLength(3);
    fireEvent.click(foldButtons[1]);
    expect(viewer).not.toHaveTextContent('"a"');
    fireEvent.click(foldButtons[1]);
    expect(viewer).toHaveTextContent('"a"');
  });

  it("renders an absent value as null rather than crashing", () => {
    render(<JsonViewer value={undefined} onCopyText={vi.fn()} />);
    expect(screen.getByLabelText("Task JSON tree")).toHaveTextContent("null");
  });
});
