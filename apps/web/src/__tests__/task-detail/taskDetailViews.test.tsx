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
  ProgressStep,
  TaskRecord,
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
}

function record(id: string, options: RecordOptions = {}): TaskRecord {
  return {
    id,
    rootTaskId: "root",
    depth: options.depth ?? 1,
    status: "queued",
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
    blockedBy: [],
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
      <OverviewView task={record("leaf")} onCopyText={noop} onOpenReader={noop} />,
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
      <OverviewView task={task} onCopyText={noop} onOpenReader={noop} />,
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
    expect(screen.getByLabelText("Latest Harness progress")).toHaveTextContent("Build Worker");
    // All three statuses stay distinct in the step list; one is resolved.
    const card = screen.getByLabelText("Latest Harness progress");
    expect(within(card).getByText("Done")).toBeInTheDocument();
    expect(within(card).getByText("Running")).toBeInTheDocument();
    expect(within(card).getByText("Pending")).toBeInTheDocument();
    expect(screen.queryByText("No tags.")).toBeNull();
  });

  it("states an accepted empty plan instead of guessing a step", () => {
    const task = record("leaf", { progress: [] });
    render(<OverviewView task={task} onCopyText={noop} onOpenReader={noop} />);

    const card = screen.getByLabelText("Latest Harness progress");
    expect(card).toHaveTextContent("The Harness reported an empty plan.");
    expect(card.querySelectorAll("li")).toHaveLength(0);
  });

  it("shows the Harness summary only when there is no Result", () => {
    const task = record("leaf");
    task.harnessSummary = "I looked at the build and it compiled.";
    const { rerender } = render(
      <OverviewView task={task} onCopyText={noop} onOpenReader={noop} />,
    );
    expect(screen.getByLabelText("Harness summary")).toHaveTextContent(
      "I looked at the build and it compiled.",
    );
    expect(screen.queryByLabelText("Task result")).toBeNull();

    // A Result always wins over the Summary.
    rerender(
      <OverviewView
        task={{ ...task, resultMarkdown: "# Result\n\nA real result." }}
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
      <OverviewView task={task} onCopyText={onCopyText} onOpenReader={noop} />,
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
  it("states that no claim, run record, and Progress exist", () => {
    render(<ClaimRunTabView task={record("leaf")} />);
    expect(screen.getByText(/No run record/)).toBeInTheDocument();
    // Claim and Progress each state the same absent fact.
    expect(screen.getAllByText("No Worker has claimed this Task.")).toHaveLength(2);
  });

  it("states a claim without Progress and without a run record", () => {
    render(<ClaimRunTabView task={claimedTask()} />);
    expect(screen.getByText("wkr_00000000000a")).toBeInTheDocument();
    expect(screen.getByText("slot-1")).toBeInTheDocument();
    // The executor kind is resolved to its Harness label.
    expect(screen.getByText("Claude Code")).toBeInTheDocument();
    expect(screen.getByText("No Harness Progress reported yet.")).toBeInTheDocument();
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
    render(
      <ClaimRunTabView
        task={task}
        progressSummary={{
          resolvedSteps: 1,
          totalSteps: 3,
          percentage: 33,
          estimatedRemainingMs: 15_000,
        }}
      />,
    );

    const list = screen.getByRole("list", { name: /harness progress steps/i });
    const rows = within(list).getAllByRole("listitem");
    expect(rows.map((row) => row.getAttribute("data-status"))).toEqual([
      "done",
      "running",
      "pending",
    ]);
    expect(within(list).getByText("Build Worker")).toBeInTheDocument();
    expect(within(list).getByText("Checking reconnect")).toBeInTheDocument();
    // Resolved counts, the floor percentage, and the reported estimate.
    expect(screen.getByText(/1 of 3 steps resolved/)).toBeInTheDocument();
    expect(screen.getByText(/33%/)).toBeInTheDocument();
    expect(screen.getByText(/Estimated remaining: 15s/)).toBeInTheDocument();
  });

  it("shows a zero estimate as reported and an unknown one as a dash", () => {
    const base = {
      resolvedSteps: 2,
      totalSteps: 2,
      percentage: 100,
      estimatedRemainingMs: 0,
    };
    const { rerender } = render(
      <ClaimRunTabView task={claimedTask({ progress: progressSteps() })} progressSummary={base} />,
    );
    expect(screen.getByText(/Estimated remaining: 0s/)).toBeInTheDocument();

    rerender(
      <ClaimRunTabView
        task={claimedTask({ progress: progressSteps() })}
        progressSummary={{ ...base, percentage: null, estimatedRemainingMs: null }}
      />,
    );
    expect(screen.getByText(/Estimated remaining: —/)).toBeInTheDocument();
    expect(screen.queryByText(/Estimated remaining: 0s/)).toBeNull();
  });

  it("keeps all five statuses distinct and leaves unknown step times as a dash", () => {
    const steps: ProgressStep[] = [
      { index: 1, title: "Plan", status: "done", startedAtMs: 1_000 },
      { index: 2, title: "Build", status: "skipped" },
      { index: 3, title: "Test", status: "blocked" },
      { index: 4, title: "Ship", status: "running" },
      { index: 5, title: "Review", status: "pending" },
    ];
    render(<ClaimRunTabView task={claimedTask({ progress: steps })} />);

    for (const label of ["Done", "Skipped", "Blocked", "Running", "Pending"]) {
      expect(screen.getByText(label)).toBeInTheDocument();
    }
    // `done` and `skipped` are both resolved but never collapsed into one status.
    expect(screen.getByText(/2 of 5 steps resolved/)).toBeInTheDocument();
    // No reported estimate means `—`, never an inferred value.
    expect(screen.getByText(/Estimated remaining: —/)).toBeInTheDocument();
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
    ...overrides,
  };
}

function activityItem(overrides: Partial<ActivityItem> & { seq: number }): ActivityItem {
  return { kind: "message", ...overrides };
}

describe("ActivityTabView", () => {
  it("states that no Activity was captured", () => {
    render(<ActivityTabView task={record("leaf")} activity={activityState([])} />);
    expect(screen.getByText(/No Activity captured/)).toBeInTheDocument();
    expect(screen.queryByRole("list", { name: /activity timeline/i })).toBeNull();
  });

  it("renders prompt, message, and tool call items in seq order with status", () => {
    const task = record("leaf");
    task.activityCount = 3;
    render(
      <ActivityTabView
        task={task}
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
    expect(within(list).getByText('{"path":"src/lib.rs"}')).toBeInTheDocument();
    expect(within(list).getByText("Completed")).toBeInTheDocument();
    expect(screen.getByText("3 captured")).toBeInTheDocument();
  });

  it("flags an errored tool call and an unknown status honestly", () => {
    const task = record("leaf");
    task.activityCount = 1;
    render(
      <ActivityTabView
        task={task}
        activity={activityState([
          activityItem({
            seq: 4,
            kind: "toolCall",
            name: "Bash",
            output: "exit 1",
            isError: true,
            status: "unknown",
          }),
        ])}
      />,
    );

    expect(screen.getByText("Unknown")).toBeInTheDocument();
    expect(screen.getByText("Error")).toBeInTheDocument();
  });

  it("offers Load more only while the Hub reports another page", () => {
    const task = record("leaf");
    task.activityCount = 250;
    const loadMore = vi.fn(async () => undefined);
    const { rerender } = render(
      <ActivityTabView
        task={task}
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
        activity={activityState([activityItem({ seq: 0, kind: "prompt", text: "p" })])}
      />,
    );
    expect(screen.queryByRole("button", { name: /load more activity/i })).toBeNull();
  });

  it("reports a load failure with a retry", () => {
    const task = record("leaf");
    task.activityCount = 5;
    const retry = vi.fn(async () => undefined);
    render(
      <ActivityTabView
        task={task}
        activity={activityState([], { error: "The Hub is restarting.", retry })}
      />,
    );

    expect(screen.getByRole("alert")).toHaveTextContent("The Hub is restarting.");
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
