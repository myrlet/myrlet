/**
 * Dedicated coverage for the split Task Detail views and the JSON viewer.
 *
 * Each tab is rendered on its own with narrow props, so a fact missing from one
 * view (a Delivery, a routing hint, a dependency the bounded read did not
 * return) is asserted in isolation rather than through the whole workspace.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  ActivityItem,
  BlockingDependency,
  ProgressStep,
  ProgressSummary,
  TaskRecord,
  TaskStatus,
  TaskTreeResponse,
} from "../../api/types";
import { ActivityTabView } from "../../components/taskDetail/ActivityTabView";
import { JsonViewer } from "../../components/taskDetail/JsonViewer";
import { tokenizeJson } from "../../components/taskDetail/jsonTokens";
import { ClaimRunTabView } from "../../components/taskDetail/ClaimRunTabView";
import { JsonTabView } from "../../components/taskDetail/JsonTabView";
import { OverviewView } from "../../components/taskDetail/OverviewView";
import { TreeView } from "../../components/taskDetail/TreeView";
import type { TaskActivityState } from "../../state/useTaskActivity";

/* --------------------------------------------------------------------- */
/* Fixtures                                                               */
/* --------------------------------------------------------------------- */

/** The architecture's three-step example, in index order. */
function progressSteps(): ProgressStep[] {
  return [
    { index: 1, title: "Build Worker", status: "done", startedAtMs: 1_000, endedAtMs: 4_000 },
    {
      index: 2,
      title: "Run tests",
      status: "running",
      detail: "Checking reconnect",
      startedAtMs: 4_000,
      estimatedEndAtMs: 12_000,
    },
    { index: 3, title: "Review results", status: "pending" },
  ];
}

/** The Hub's derived summary for `progressSteps()`: 1 of 3 resolved, 15 s reported. */
function progressSummary(overrides: Partial<ProgressSummary> = {}): ProgressSummary {
  return {
    resolvedSteps: 1,
    totalSteps: 3,
    percentage: 33,
    estimatedRemainingMs: 15_000,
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
  readonly progress?: ProgressStep[] | null;
  readonly resultMarkdown?: string | null;
  readonly status?: TaskStatus;
  readonly blockedBy?: BlockingDependency[];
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
    claimedAtMs: null,
    cancelState: null,
    cancelReason: null,
    progress: options.progress ?? null,
    blockedBy: options.blockedBy ?? [],
    resultMarkdown: options.resultMarkdown ?? null,
    resultSha256: null,
    resultRecordedAtMs: options.resultMarkdown == null ? null : 1_700_000_000_200,
    harnessSummary: null,
    activityCount: 0,
    run: null,
    subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    task: {
      clientRef: null,
      parentTaskId: options.parentTaskId ?? null,
      sourceTaskId: null,
      dependencies: [],
      category: "general",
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

function tree(tasks: TaskRecord[], truncated = false): TaskTreeResponse {
  return { rootTaskId: "root", tasks, related: [], relatedTruncated: false, truncated };
}

const noop = (): void => undefined;

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

/* --------------------------------------------------------------------- */
/* Overview                                                               */
/* --------------------------------------------------------------------- */

describe("OverviewView", () => {
  it("states absent facts instead of guessing them", () => {
    render(
      <OverviewView
        task={record("leaf")}
        progressSummary={null}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );

    expect(screen.getByText("— (unclaimed)")).toBeInTheDocument();
    expect(screen.getByText("— (no owner)")).toBeInTheDocument();
    expect(screen.getByText("Queued")).toBeInTheDocument();
    expect(screen.getByText("No routing constraints; any eligible Worker/Slot matches.")).toBeInTheDocument();
    expect(screen.getByText("No tags.")).toBeInTheDocument();
    // No Result, no Summary, and no Progress means none of those sections exist.
    expect(screen.queryByLabelText("Task result")).toBeNull();
    expect(screen.queryByLabelText("Harness summary")).toBeNull();
    expect(screen.queryByLabelText("Latest Harness progress")).toBeNull();
    expect(document.querySelector(".result-section")).toBeNull();
    expect(screen.getByText("Work on leaf.")).toBeInTheDocument();
  });

  it("shows routing hints, tags, the claiming Worker, and the latest Progress steps", () => {
    const task = record("leaf", {
      claimedWorkerId: "wkr_00000000000a",
      slotId: "slot-1",
      executorKind: "claude",
      progress: progressSteps(),
    });
    task.task.category = "release";
    task.task.tags = ["urgent", "ci"];
    task.task.routing = {
      requiredCapabilities: ["rust", "docker"],
      preferredWorkerId: "wkr_00000000000a",
      preferredRole: "builder",
      preferredExecutorKind: "claude",
    };

    render(
      <OverviewView
        task={task}
        progressSummary={progressSummary()}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );

    expect(screen.getByText("release")).toBeInTheDocument();
    expect(
      within(screen.getByTitle("capability: rust")).getByText("rust"),
    ).toBeInTheDocument();
    expect(
      within(screen.getByTitle("worker: wkr_00000000000a")).getByText("wkr_00000000000a"),
    ).toBeInTheDocument();
    expect(within(screen.getByTitle("role: builder")).getByText("builder")).toBeInTheDocument();
    expect(
      within(screen.getByTitle("executor: claude")).getByText("claude"),
    ).toBeInTheDocument();
    expect(screen.getByText("urgent")).toBeInTheDocument();
    expect(screen.getByText("ci")).toBeInTheDocument();
    // The claim's Worker is the same fact the routing hint repeats.
    expect(screen.getAllByText("wkr_00000000000a")).toHaveLength(2);
    const card = screen.getByLabelText("Latest Harness progress");
    expect(card).toHaveTextContent("Build Worker");
    // The Hub summary's counts and percentage are shown exactly as reported.
    expect(card).toHaveTextContent("1/3 · 33%");
    // All three statuses stay distinct in the step list.
    expect(within(card).getByText("Done")).toBeInTheDocument();
    expect(within(card).getByText("Running")).toBeInTheDocument();
    expect(within(card).getByText("Pending")).toBeInTheDocument();
    expect(screen.queryByText("No tags.")).toBeNull();
  });

  it("draws the supplemental meter under the Latest Progress header before the steps", () => {
    const task = record("leaf", { progress: progressSteps() });
    render(
      <OverviewView
        task={task}
        progressSummary={progressSummary()}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );

    const card = screen.getByLabelText("Latest Harness progress");
    const meter = within(card).getByRole("progressbar");
    expect(meter).toHaveAttribute("aria-valuemin", "0");
    expect(meter).toHaveAttribute("aria-valuemax", "3");
    expect(meter).toHaveAttribute("aria-valuenow", "1");
    expect(meter.getAttribute("aria-valuetext")).toContain("1 of 3 steps resolved");

    // Header counts, then the meter, then the ordered steps.
    const head = within(card).getByText("LATEST PROGRESS");
    const list = within(card).getByRole("list");
    expect(head.compareDocumentPosition(meter) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(meter.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // The counts above stay the authoritative statement; the meter adds no text.
    expect(meter.textContent).toBe("");
    expect(card).toHaveTextContent("1/3 · 33%");
  });

  it("draws an empty meter for an accepted empty plan, never a full or hidden one", () => {
    const task = record("leaf", { progress: [] });
    render(
      <OverviewView
        task={task}
        progressSummary={progressSummary({
          resolvedSteps: 0,
          totalSteps: 0,
          percentage: null,
          estimatedRemainingMs: null,
        })}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );

    const card = screen.getByLabelText("Latest Harness progress");
    const meter = within(card).getByRole("progressbar");
    expect(meter).toHaveAttribute("aria-valuemax", "0");
    expect(meter).toHaveAttribute("aria-valuenow", "0");
    expect(meter.getAttribute("aria-valuetext")).toBe("Empty plan");
    expect(meter.style.getPropertyValue("--progress-value")).toBe("0%");
    expect(meter.style.getPropertyValue("--progress-value")).not.toBe("100%");
  });

  it("draws a full meter for a fully resolved plan", () => {
    const task = record("leaf", { progress: progressSteps() });
    render(
      <OverviewView
        task={task}
        progressSummary={progressSummary({
          resolvedSteps: 3,
          totalSteps: 3,
          percentage: 100,
          estimatedRemainingMs: 0,
        })}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );

    const meter = within(screen.getByLabelText("Latest Harness progress")).getByRole(
      "progressbar",
    );
    expect(meter).toHaveAttribute("aria-valuenow", "3");
    expect(meter).toHaveAttribute("aria-valuemax", "3");
    expect(meter.style.getPropertyValue("--progress-value")).toBe("100%");
  });

  it("states an accepted empty plan instead of guessing a step", () => {
    const task = record("leaf", { progress: [] });
    render(
      <OverviewView
        task={task}
        progressSummary={progressSummary({ resolvedSteps: 0, totalSteps: 0, percentage: null, estimatedRemainingMs: null })}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );

    const card = screen.getByLabelText("Latest Harness progress");
    expect(card).toHaveTextContent("The Harness reported an empty plan.");
    // Zero counts still read as an empty plan, without a fabricated percentage.
    expect(card).toHaveTextContent("0/0");
    expect(card.textContent).not.toMatch(/%/);
    expect(card.querySelectorAll("li")).toHaveLength(0);
  });

  it("shows the Harness summary only when there is no Result", () => {
    const task = record("leaf");
    task.harnessSummary = "I looked at the build and it compiled.";
    const { rerender } = render(
      <OverviewView task={task} progressSummary={null} onCopyText={noop} onOpenReader={noop} />,
    );
    expect(screen.getByLabelText("Harness summary")).toHaveTextContent(
      "I looked at the build and it compiled.",
    );
    // The Markdown summary leads the metadata facts, above Prompt and the grid.
    const grid = document.querySelector<HTMLElement>(".meta-grid-2x2")!;
    expect(precedes(screen.getByLabelText("Harness summary"), grid)).toBe(true);
    expect(precedes(screen.getByLabelText("Harness summary"), screen.getByText("Prompt")))
      .toBe(true);
    expect(screen.queryByLabelText("Task result")).toBeNull();

    // A Result always wins over the Summary.
    rerender(
      <OverviewView
        task={{ ...task, resultMarkdown: "# Result\n\nA real result." }}
        progressSummary={null}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );
    expect(screen.queryByLabelText("Harness summary")).toBeNull();
    expect(screen.getByLabelText("Task result")).toBeInTheDocument();
  });

  it("copies the Prompt and the complete Result Markdown verbatim", () => {
    const onCopyText = vi.fn();
    const task = record("leaf", { resultMarkdown: "# Summary\n\nEverything ran." });

    render(
      <OverviewView
        task={task}
        progressSummary={null}
        onCopyText={onCopyText}
        onOpenReader={noop}
      />,
    );

    fireEvent.click(screen.getByTitle("Copy Prompt"));
    expect(onCopyText).toHaveBeenCalledWith("Prompt", "Work on leaf.");

    const result = screen.getByLabelText("Task result");
    fireEvent.click(within(result).getByRole("button", { name: /copy markdown/i }));
    expect(onCopyText).toHaveBeenCalledWith("Result", "# Summary\n\nEverything ran.");
  });

  it("opens the reader from the Result block only when the preview offers it", () => {
    const onOpenReader = vi.fn();
    // jsdom reports every box as 0px, so a short Result is never clipped.
    render(
      <OverviewView
        task={record("leaf", { resultMarkdown: "Short result." })}
        progressSummary={null}
        onCopyText={noop}
        onOpenReader={onOpenReader}
      />,
    );
    const result = screen.getByLabelText("Task result");
    expect(within(result).queryByRole("button", { name: /read full result/i })).toBeNull();
    expect(onOpenReader).not.toHaveBeenCalled();
  });
});

/* --------------------------------------------------------------------- */
/* Overview contextual order                                              */
/* --------------------------------------------------------------------- */

/** True when `first` is painted before `second` in document order. */
function precedes(first: Element, second: Element): boolean {
  return (
    (first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
  );
}

describe("OverviewView contextual order", () => {
  /** The status/owner/category/worker grid; everything contextual leads it. */
  function metaGrid(): HTMLElement {
    return document.querySelector<HTMLElement>(".meta-grid-2x2")!;
  }

  it("leads a dispatched Task with the latest Harness Progress steps and summary", () => {
    const task = record("leaf", {
      status: "dispatched",
      executorKind: "claude",
      progress: progressSteps(),
    });
    task.claimedWorkerId = "wkr_00000000000a";
    task.slotId = "slot-1";

    render(
      <OverviewView
        task={task}
        progressSummary={progressSummary()}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );

    const card = screen.getByLabelText("Latest Harness progress");
    expect(card).toHaveTextContent("Build Worker");
    // Counts, percentage, and the reported estimate come from the Hub summary.
    expect(card).toHaveTextContent("1/3 · 33%");
    expect(card).toHaveTextContent("Est. 15s");
    // Exactly one Progress section, in front of the metadata grid.
    expect(screen.getAllByLabelText("Latest Harness progress")).toHaveLength(1);
    expect(precedes(card, metaGrid())).toBe(true);
    expect(precedes(card, screen.getByText("Prompt"))).toBe(true);
  });

  it("states an unreported dispatched Progress in one quiet sentence before the facts", () => {
    const task = record("leaf", { status: "dispatched", executorKind: "claude" });
    task.claimedWorkerId = "wkr_00000000000a";

    render(
      <OverviewView task={task} progressSummary={null} onCopyText={noop} onOpenReader={noop} />,
    );

    const card = screen.getByLabelText("Latest Harness progress");
    expect(card).toHaveTextContent("No Harness Progress reported yet.");
    // One sentence only: no separate execution-start explainer.
    expect(card.querySelectorAll(".overview-progress-text")).toHaveLength(1);
    expect(card.textContent).not.toMatch(/execution-start evidence/i);
    expect(card).toHaveAttribute("data-empty", "true");
    expect(precedes(card, metaGrid())).toBe(true);
    // The claim is a fact; it is never rendered as a start verdict.
    expect(screen.queryByText("Running")).toBeNull();
  });

  it("lists the actual unresolved prerequisites for a held Task and opens one", () => {
    const task = record("leaf", {
      status: "held",
      blockedBy: [
        { taskId: "task-blocked-c", status: "held" },
        { taskId: "task-running-a", status: "dispatched" },
        { taskId: "task-queued-b", status: "queued" },
      ],
    });
    const onSelectTask = vi.fn();

    render(
      <OverviewView
        task={task}
        progressSummary={null}
        onCopyText={noop}
        onOpenReader={noop}
        onSelectTask={onSelectTask}
      />,
    );

    const section = screen.getByLabelText("Blocking dependencies");
    expect(within(section).getByText("3 prerequisites unfinished")).toBeInTheDocument();
    // Ordered by how close each prerequisite is to running, never by ID.
    const orderedIds = Array.from(section.querySelectorAll(".dep-card-main")).map(
      (node) => node.getAttribute("aria-label"),
    );
    expect(orderedIds).toEqual([
      "Open blocking Task task-running-a",
      "Open blocking Task task-queued-b",
      "Open blocking Task task-blocked-c",
    ]);
    // Each blocking Task's ID appears once, with the full value in its name.
    expect(within(section).queryAllByText("task-running-a")).toHaveLength(0);
    expect(
      within(section).getByRole("button", { name: "Open blocking Task task-running-a" }),
    ).toBeInTheDocument();
    expect(within(section).getByText("task-running")).toBeInTheDocument();

    fireEvent.click(within(section).getByRole("button", { name: "Open blocking Task task-queued-b" }));
    expect(onSelectTask).toHaveBeenCalledWith("task-queued-b");
    // The lead is in front of the metadata grid, followed by the Prompt, and
    // no duplicate Progress block is rendered.
    expect(precedes(section, metaGrid())).toBe(true);
    expect(precedes(section, screen.getByText("Prompt"))).toBe(true);
    expect(screen.queryByLabelText("Latest Harness progress")).toBeNull();
  });

  it("says so when a held Task records no blocking dependency", () => {
    render(
      <OverviewView
        task={record("leaf", { status: "held" })}
        progressSummary={null}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );
    expect(
      screen.getByText("No blocking dependency is recorded for this Held Task."),
    ).toBeInTheDocument();
    expect(screen.queryByLabelText("Blocking dependencies")).toBeNull();
  });

  it("renders blocking rows as facts only when no select callback is supplied", () => {
    render(
      <OverviewView
        task={record("leaf", {
          status: "held",
          blockedBy: [{ taskId: "dep-1", status: "queued" }],
        })}
        progressSummary={null}
        onCopyText={noop}
        onOpenReader={noop}
      />,
    );
    const button = screen.getByRole("button", { name: "Open blocking Task dep-1" });
    expect(button).toBeDisabled();
    expect(screen.getByText("1 prerequisite unfinished")).toBeInTheDocument();
  });

  it("leads a finished Task with its Result, once, before the metadata grid", () => {
    const task = record("leaf", {
      status: "finished",
      resultMarkdown: "# Done\n\nHandled by the Harness.",
    });
    task.finishedAtMs = 1_700_000_000_300;
    task.harnessSummary = "A summary that must not replace the Result.";

    render(
      <OverviewView task={task} progressSummary={null} onCopyText={noop} onOpenReader={noop} />,
    );

    expect(screen.getAllByLabelText("Task result")).toHaveLength(1);
    const result = screen.getByLabelText("Task result");
    expect(precedes(result, metaGrid())).toBe(true);
    expect(precedes(result, screen.getByText("Prompt"))).toBe(true);
    expect(precedes(result, screen.getByText("Timestamps"))).toBe(true);
    // The Summary never appears beside a Result.
    expect(screen.queryByLabelText("Harness summary")).toBeNull();
  });

  it("states a finished Task without a Result and keeps the Summary distinct", () => {
    const task = record("leaf", { status: "finished" });
    task.finishedAtMs = 1_700_000_000_300;
    task.harnessSummary = "I looked at the build and it compiled.";

    render(
      <OverviewView task={task} progressSummary={null} onCopyText={noop} onOpenReader={noop} />,
    );

    expect(screen.getByText("No Result was written for this Task.")).toBeInTheDocument();
    expect(screen.getByLabelText("Task result")).toHaveTextContent(
      "No Result was written for this Task.",
    );
    // The Summary is its own section, labelled as not a Result.
    expect(screen.getByLabelText("Harness summary")).toHaveTextContent(
      "I looked at the build and it compiled.",
    );
    expect(screen.queryByLabelText("Latest Harness progress")).toBeNull();
  });
});

/* --------------------------------------------------------------------- */
/* Tree & Deps                                                            */
/* --------------------------------------------------------------------- */

describe("TreeView", () => {
  it("states a directly created Task and that related Tasks were not loaded", () => {
    render(<TreeView task={record("leaf")} tree={null} onSelectTask={noop} />);

    expect(
      screen.getByText("No source Task; this Task was created directly."),
    ).toBeInTheDocument();
    expect(screen.getByText("No sibling dependencies declared.")).toBeInTheDocument();
    // The empty read and the empty mini-tree each state it, as every tab does.
    expect(screen.getAllByText("Related Tasks were not loaded.")).toHaveLength(2);
  });

  it("resolves known dependencies, flags a missing parent, and reports truncation", () => {
    const leaf = record("leaf", { parentTaskId: "missing-parent" });
    leaf.task.dependencies = ["dep-known", "dep-missing"];
    const read = tree([record("root"), record("dep-known", { title: "Known" })], true);

    const onSelectTask = vi.fn();
    render(<TreeView task={leaf} tree={read} onSelectTask={onSelectTask} />);

    // The dependency card and the mini-tree both name the resolved Task.
    expect(screen.getAllByText("Known")).toHaveLength(2);
    expect(screen.getByText("Not in the loaded Task tree")).toBeInTheDocument();
    expect(
      screen.getByText("The related-Task tree read was truncated; some Tasks may be missing."),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByText("Not in the loaded Task tree"));
    expect(onSelectTask).toHaveBeenCalledWith("dep-missing");
  });

  it("opens a resolved dependency and hides the truncation notice when the read is complete", () => {
    const leaf = record("leaf");
    leaf.task.dependencies = ["dep-known"];
    const read = tree([record("root"), record("dep-known", { title: "Known" })]);

    const onSelectTask = vi.fn();
    render(<TreeView task={leaf} tree={read} onSelectTask={onSelectTask} />);

    expect(
      screen.queryByText(/tree read was truncated/i),
    ).toBeNull();
    fireEvent.click(screen.getAllByText("Known")[0]);
    expect(onSelectTask).toHaveBeenCalledWith("dep-known");
  });

  it("opens a dependency the tree read missed when the related read resolves it", () => {
    const leaf = record("leaf");
    leaf.task.dependencies = ["dep-related"];
    const read: TaskTreeResponse = {
      rootTaskId: "root",
      tasks: [leaf],
      related: [
        { id: "dep-related", parentTaskId: "root", depth: 2, dependencies: [], blockedBy: [], title: "Related sibling", status: "dispatched" },
      ],
      relatedTruncated: false,
      truncated: false,
    };
    const onSelectTask = vi.fn();
    render(<TreeView task={leaf} tree={read} onSelectTask={onSelectTask} />);

    // The bounded related read supplies a real title and status, not a dead label.
    expect(screen.queryByText("Not in the loaded Task tree")).toBeNull();
    const card = screen.getByTitle("Open dependency dep-related");
    expect(within(card).getByText("Related sibling")).toBeInTheDocument();
    // The related read's status is shown as the compact badge's accessible label.
    expect(
      within(card.closest(".dep-card") as HTMLElement).getByLabelText("Dispatched"),
    ).toBeInTheDocument();

    fireEvent.click(card);
    expect(onSelectTask).toHaveBeenCalledWith("dep-related");
  });

  it("opens a source Task when the definition carries one", () => {
    const leaf = record("leaf");
    leaf.task.sourceTaskId = "source-1";
    const onSelectTask = vi.fn();
    render(<TreeView task={leaf} tree={null} onSelectTask={onSelectTask} />);

    fireEvent.click(screen.getByTitle("Open source Task source-1"));
    expect(onSelectTask).toHaveBeenCalledWith("source-1");
  });

  it("renders the Context Mini-Tree with the current Task marked and cycles listed once", () => {
    const tasks = [
      record("root", { depth: 1 }),
      record("a", { parentTaskId: "root", depth: 2, createdAtMs: 20 }),
      record("b", { parentTaskId: "root", depth: 2, createdAtMs: 10 }),
    ];
    const onSelectTask = vi.fn();
    render(<TreeView task={tasks[1]} tree={tree(tasks)} onSelectTask={onSelectTask} />);

    const nodes = document.querySelectorAll<HTMLElement>(".mini-tree-node");
    expect(Array.from(nodes).map((node) => node.title.split(" ")[0])).toEqual([
      "root",
      "b",
      "a",
    ]);
    const current = document.querySelector('.mini-tree-node[data-current="true"]');
    expect(current?.getAttribute("aria-current")).toBe("true");
    expect(current?.textContent).toContain("a");

    fireEvent.click(nodes[0]);
    expect(onSelectTask).toHaveBeenCalledWith("root");
  });

  it("lists every member of a parent cycle exactly once", () => {
    const read = tree([
      record("a", { parentTaskId: "b", depth: 2 }),
      record("b", { parentTaskId: "a", depth: 2 }),
    ]);
    render(<TreeView task={read.tasks[0]} tree={read} onSelectTask={noop} />);

    expect(document.querySelectorAll(".mini-tree-node")).toHaveLength(2);
  });
});

/* --------------------------------------------------------------------- */
/* Claim & Run                                                             */
/* --------------------------------------------------------------------- */

function claimedTask(options: Partial<RecordOptions> = {}): TaskRecord {
  const task = record("leaf", {
    claimedWorkerId: "wkr_00000000000a",
    slotId: "slot-1",
    executorKind: "claude",
    ...options,
  });
  task.claimedAtMs = 1_700_000_000_000;
  return task;
}

describe("ClaimRunTabView", () => {
  it("states that no claim or run record exists", () => {
    render(<ClaimRunTabView task={record("leaf")} />);
    expect(screen.getByText(/No run record/)).toBeInTheDocument();
    // The Claim section states the missing claim; the Progress steps section
    // states the missing report on its own, never repeating the claim absence.
    expect(screen.getAllByText("No Worker has claimed this Task.")).toHaveLength(1);
    expect(screen.getByText("No Harness Progress reported yet.")).toBeInTheDocument();
  });

  it("shows the latest Harness Progress for an unclaimed Task", () => {
    // A coordination parent finished via `tasks finish` keeps its latest report
    // on the Hub even though no Worker claimed it.
    render(<ClaimRunTabView task={record("leaf", { progress: progressSteps() })} />);

    // The Claim section still states that no Worker claimed this Task.
    expect(screen.getByText("No Worker has claimed this Task.")).toBeInTheDocument();
    expect(screen.queryByText("No Harness Progress reported yet.")).toBeNull();
    // The actual report renders under Progress steps.
    const list = screen.getByRole("list", { name: /harness progress steps/i });
    expect(within(list).getByText("Build Worker")).toBeInTheDocument();
    // The report-level counts, percentage, estimate, and meter are deduped into
    // the Overview card; this tab states the steps and their Harness times only.
    expect(screen.queryByText(/1 of 3 steps resolved/)).toBeNull();
    expect(screen.queryByText(/Estimated remaining:/)).toBeNull();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("states a claim without a run record", () => {
    render(<ClaimRunTabView task={claimedTask()} />);
    expect(screen.getByText("wkr_00000000000a")).toBeInTheDocument();
    expect(screen.getByText("slot-1")).toBeInTheDocument();
    // The executor kind is resolved to its Harness label.
    expect(screen.getByText("Claude Code")).toBeInTheDocument();
    expect(screen.getByText(/No run record/)).toBeInTheDocument();
  });

  it("renders the run record: model, session, duration, and token usage", () => {
    const task = claimedTask();
    task.run = {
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
    };
    render(<ClaimRunTabView task={task} />);

    expect(screen.getByText("claude-sonnet-5-5")).toBeInTheDocument();
    expect(screen.getByText("sess_abc")).toBeInTheDocument();
    // 95 s from the Harness process's own start/end stamps.
    expect(screen.getByText("1m 35s")).toBeInTheDocument();
    expect(screen.getByText(/input 1200/)).toBeInTheDocument();
    expect(screen.getByText(/output 340/)).toBeInTheDocument();
    // A token the Harness never emitted is not invented.
    expect(screen.queryByText(/reasoning/)).toBeNull();
  });

  it("states an absent model and an unfinished duration instead of guessing", () => {
    const task = claimedTask();
    task.run = {
      executorKind: "codex",
      model: null,
      sessionId: null,
      startedAtMs: 1_700_000_000_000,
      endedAtMs: null,
      usage: null,
    };
    render(<ClaimRunTabView task={task} />);

    // Model and Session were both never emitted: two explicit empty cells.
    expect(screen.getAllByText("— (not emitted)")).toHaveLength(2);
    // Duration is unknown while the run has not ended, never an estimate.
    expect(screen.queryByText(/\ds$/)).toBeNull();
  });

  it("keeps an uncertain cancellation and its reason visible", () => {
    const task = claimedTask();
    task.status = "cancelled";
    task.cancelState = "uncertain";
    task.cancelReason = "Worker disconnected mid-cancel.";
    render(<ClaimRunTabView task={task} />);

    expect(screen.getByText("Cancel uncertain")).toBeInTheDocument();
    expect(screen.getByText("Worker disconnected mid-cancel.")).toBeInTheDocument();
  });

  it("renders every step in index order with its status and Harness times", () => {
    const task = claimedTask({ progress: progressSteps() });
    render(<ClaimRunTabView task={task} />);

    const list = screen.getByRole("list", { name: /harness progress steps/i });
    const rows = within(list).getAllByRole("listitem");
    expect(rows.map((row) => row.getAttribute("data-status"))).toEqual([
      "done",
      "running",
      "pending",
    ]);
    expect(within(list).getByText("Build Worker")).toBeInTheDocument();
    expect(within(list).getByText("Checking reconnect")).toBeInTheDocument();
    // The actual step times the Harness reported are shown verbatim.
    expect(within(list).getAllByText(/Start 1970-01-01/)).toHaveLength(2);
  });

  it("draws no report-level meter or counts on the Claim & Run tab", () => {
    const task = claimedTask({ progress: progressSteps() });
    render(<ClaimRunTabView task={task} />);

    // Those live on the Overview's `Latest Harness progress` card only.
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.queryByText(/1 of 3 steps resolved/)).toBeNull();
    expect(screen.queryByText(/33%/)).toBeNull();
    expect(screen.queryByText(/Estimated remaining:/)).toBeNull();
    // The steps themselves stay, in order, under the tab's own heading.
    expect(screen.getByRole("heading", { name: "Progress steps" })).toBeInTheDocument();
    expect(screen.getByRole("list", { name: /harness progress steps/i })).toBeInTheDocument();
  });

  it("states an empty plan and no report distinctly", () => {
    const { rerender } = render(<ClaimRunTabView task={claimedTask({ progress: [] })} />);
    expect(screen.getByText("The Harness reported an empty plan.")).toBeInTheDocument();

    rerender(<ClaimRunTabView task={claimedTask({ progress: null })} />);
    expect(screen.getByText("No Harness Progress reported yet.")).toBeInTheDocument();
  });
});

/* --------------------------------------------------------------------- */
/* Activity                                                               */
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

describe("ActivityTabView", () => {
  const copy = (): void => undefined;

  it("states that no Activity was captured", () => {
    render(
      <ActivityTabView task={record("leaf")} activity={activityState([])} onCopyText={copy} />,
    );
    expect(screen.getByText(/No Activity captured/)).toBeInTheDocument();
    expect(screen.queryByRole("list", { name: /activity timeline/i })).toBeNull();
  });

  it("states Loading Activity on the first paint of a tab with captured items", () => {
    // The Task already proves items exist; nothing has been read yet, so the
    // first paint promises the read instead of claiming it is empty.
    const task = record("leaf");
    task.activityCount = 4;
    render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([], { awaitingFirstPage: true })}
      />,
    );
    expect(screen.getByText("Loading Activity…")).toBeInTheDocument();
    expect(screen.queryByText(/No Activity captured/)).toBeNull();
    expect(screen.queryByText("Activity is not loaded yet.")).toBeNull();
  });

  it("does not claim to be loading when no read can start or the read failed", () => {
    const task = record("leaf");
    task.activityCount = 4;
    // No session / no selected Task: the hook reports no pending read.
    const { rerender } = render(
      <ActivityTabView task={task} onCopyText={copy} activity={activityState([])} />,
    );
    expect(screen.getByText("Activity is not loaded yet.")).toBeInTheDocument();

    // A failed read surfaces its own alert, never a permanent spinner.
    rerender(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([], { error: "The Hub is restarting." })}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("The Hub is restarting.");
    expect(screen.queryByText("Loading Activity…")).toBeNull();
  });

  it("renders prompt and message items inline and tool calls as compact rows", () => {
    const task = record("leaf");
    task.activityCount = 3;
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
    expect(within(list).getByText("Reading the build files.")).toBeInTheDocument();
    expect(within(list).getByText("Read")).toBeInTheDocument();
    // The tool row is compact: its one-line input hint is present, the full
    // output is not rendered until the row is expanded.
    expect(within(list).getByText('{"path":"src/lib.rs"}')).toBeInTheDocument();
    expect(within(list).queryByText("fn main() {}")).toBeNull();
    expect(within(list).getByText("Completed")).toBeInTheDocument();
    expect(screen.getByText("3 captured")).toBeInTheDocument();
  });

  it("expands a tool row into the complete input and output with copy actions", () => {
    const task = record("leaf");
    task.activityCount = 1;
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
    const controlled = toggle.getAttribute("aria-controls");
    expect(controlled).toBe("activity-item-7");
    expect(document.getElementById("activity-item-7")).toBeNull();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    const body = document.getElementById("activity-item-7");
    expect(body).not.toBeNull();
    // Complete values verbatim, not the bounded preview.
    const values = Array.from(
      (body as HTMLElement).querySelectorAll(".activity-io-value"),
    ).map((node) => node.textContent);
    expect(values).toEqual(["cargo test --workspace", hugeOutput]);
    expect((body as HTMLElement).querySelectorAll(".activity-io-value")[1]?.textContent)
      .toHaveLength(hugeOutput.length);

    fireEvent.click(within(body as HTMLElement).getByTitle("Copy tool output"));
    expect(onCopyText).toHaveBeenCalledWith("tool Bash output", hugeOutput);
    fireEvent.click(within(body as HTMLElement).getByTitle("Copy tool input"));
    expect(onCopyText).toHaveBeenCalledWith("tool Bash input", "cargo test --workspace");

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(document.getElementById("activity-item-7")).toBeNull();
  });

  it("keeps an expanded tool row open when the same seq is corrected in place", () => {
    const task = record("leaf");
    task.activityCount = 1;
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
    const toggle = screen.getByRole("button", { name: /bash/i });
    fireEvent.click(toggle);
    const body = document.getElementById("activity-item-3") as HTMLElement;
    expect(body).toHaveTextContent("No output yet");
    (within(body).getByTitle("Copy tool input") as HTMLButtonElement).focus();
    expect(document.activeElement).toBe(within(body).getByTitle("Copy tool input"));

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
    // Same `seq`, same DOM node: open, showing the completed output, focus kept.
    expect(screen.getByRole("button", { name: /bash/i })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    const updated = document.getElementById("activity-item-3") as HTMLElement;
    expect(updated).toHaveTextContent("ok. 42 passed");
    expect(updated.querySelector("button[title='Copy tool input']")).not.toBeNull();
  });

  it("differentiates a reported error from a running call and a missing output", () => {
    const task = record("leaf");
    task.activityCount = 2;
    const { rerender } = render(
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

    // The Harness's own report is labelled as such, never as a Task failure.
    const errorBadge = screen.getByText("Reported error");
    expect(errorBadge).toBeInTheDocument();
    expect(errorBadge.getAttribute("title")).toMatch(/not a Task verdict/i);
    expect(screen.queryByText(/failed/i)).toBeNull();

    rerender(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([
          activityItem({ seq: 4, kind: "toolCall", name: "Bash", status: "running" }),
        ])}
      />,
    );
    expect(screen.getByText("Running")).toBeInTheDocument();
    expect(screen.queryByText("Reported error")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /bash/i }));
    expect(screen.getByText(/No output yet/)).toBeInTheDocument();
  });

  it("filters to reported errors only and back to every captured item", () => {
    const task = record("leaf");
    task.activityCount = 3;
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
    expect(within(filterRow).getByRole("button", { name: /^all$/i })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    // The error count is stated on the Errors only choice.
    expect(
      within(filterRow).getByRole("button", { name: /errors only/i }),
    ).toHaveTextContent("1");
    expect(document.querySelectorAll(".activity-row")).toHaveLength(3);

    fireEvent.click(within(filterRow).getByRole("button", { name: /errors only/i }));
    const list = screen.getByRole("list", { name: /activity timeline/i });
    const rows = within(list).getAllByRole("listitem");
    // Only the Harness-reported error survives; messages and clean calls hide.
    expect(rows.map((row) => row.querySelector(".activity-seq")?.textContent)).toEqual(["2"]);
    expect(within(list).getByText("Reported error")).toBeInTheDocument();
    expect(within(list).queryByText("Reading the build files.")).toBeNull();

    // Tool calls show only the two tool rows.
    fireEvent.click(within(filterRow).getByRole("button", { name: /tool calls/i }));
    const toolRows = within(screen.getByRole("list", { name: /activity timeline/i }))
      .getAllByRole("listitem");
    expect(toolRows).toHaveLength(2);
    expect(toolRows.map((row) => row.querySelector(".activity-seq")?.textContent)).toEqual([
      "2",
      "3",
    ]);

    fireEvent.click(within(filterRow).getByRole("button", { name: /^all$/i }));
    expect(document.querySelectorAll(".activity-row")).toHaveLength(3);
  });

  it("states when no tool call was reported as an error", () => {
    const task = record("leaf");
    task.activityCount = 1;
    render(
      <ActivityTabView
        task={task}
        onCopyText={copy}
        activity={activityState([
          activityItem({ seq: 1, kind: "message", text: "All good." }),
        ])}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /errors only/i }));
    expect(screen.getByText("No tool call was reported as an error.")).toBeInTheDocument();
    expect(screen.queryByRole("list", { name: /activity timeline/i })).toBeNull();
  });

  it("offers Load more only while the Hub reports another page", () => {
    const task = record("leaf");
    task.activityCount = 250;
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
    const task = record("leaf");
    task.activityCount = 5;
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

describe("tokenizeJson", () => {
  it("classifies keys, strings, numbers, literals, and punctuation", () => {
    const tokens = tokenizeJson('{"id":"t1","n":-2.5e3,"ok":true,"x":null}');
    const kinds = tokens.filter((token) => token.kind !== "plain");
    expect(kinds.map((token) => token.text)).toEqual([
      "{",
      '"id"',
      ":",
      '"t1"',
      ",",
      '"n"',
      ":",
      "-2.5e3",
      ",",
      '"ok"',
      ":",
      "true",
      ",",
      '"x"',
      ":",
      "null",
      "}",
    ]);
    expect(
      tokens.find((token) => token.text === '"id"')?.kind,
    ).toBe("key");
    expect(
      tokens.find((token) => token.text === '"t1"')?.kind,
    ).toBe("string");
    expect(tokens.find((token) => token.text === "true")?.kind).toBe("literal");
  });

  it("keeps text the pattern does not recognize as plain", () => {
    expect(tokenizeJson("not json at all")).toEqual([
      { text: "not json at all", kind: "plain" },
    ]);
    expect(tokenizeJson("")).toEqual([]);
  });
});

describe("JsonViewer", () => {
  it("renders the serialized value with highlighted tokens", () => {
    render(<JsonViewer value={{ id: "t1", n: 2, ok: false }} />);
    const viewer = screen.getByLabelText("Task JSON");
    expect(viewer).toHaveClass("json-viewer");
    expect(viewer).toHaveAttribute("tabindex", "0");
    expect(viewer.querySelector(".json-key")?.textContent).toBe('"id"');
    expect(viewer.querySelector(".json-string")?.textContent).toBe('"t1"');
    expect(viewer.querySelector(".json-number")?.textContent).toBe("2");
    expect(viewer.querySelector(".json-literal")?.textContent).toBe("false");
    expect(viewer.textContent).toContain('"id"');
  });

  it("renders an absent value as null rather than crashing", () => {
    render(<JsonViewer value={undefined} />);
    expect(screen.getByLabelText("Task JSON").textContent).toBe("null");
  });
});

describe("JsonTabView", () => {
  it("copies the pretty-printed Task JSON and the CLI command", () => {
    const onCopyText = vi.fn();
    const task = record("leaf");
    render(<JsonTabView task={task} onCopyText={onCopyText} />);

    fireEvent.click(screen.getByTitle("Copy the full Task JSON"));
    expect(onCopyText).toHaveBeenCalledWith("Task JSON", JSON.stringify(task, null, 2));

    expect(screen.getByText("myrlet tasks show leaf")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Copy CLI command" }));
    expect(onCopyText).toHaveBeenCalledWith("CLI command", "myrlet tasks show leaf");
  });
});
