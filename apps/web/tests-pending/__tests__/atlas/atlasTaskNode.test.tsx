/**
 * Board Task card: a fixed four-part rhythm at a fixed footprint.
 *
 * Every card states the same four things in the same places — micro-meta (one
 * semantic state indicator, compact relation chips, the last Hub write), a
 * two-line title, one no-wrap signal row for its state, and a claim footer —
 * so scanning the board never jumps. These tests pin that structure, the
 * single-indicator rule, the per-state facts, and the segmented meter rule.
 */

import "@testing-library/jest-dom/vitest";

import { readFileSync } from "node:fs";
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type {
  BlockingDependency,
  ProgressSummary,
  SnapshotTaskSummary,
  TaskRecord,
  WorkerRecord,
} from "../../api/types";
import { AtlasTaskNode } from "../../components/atlas/AtlasTaskNode";
import type { AtlasDensity } from "../../components/atlas/atlasViewport";
import { NODE_HEIGHT, NODE_WIDTH } from "../../components/workAtlasLayout";

const CREATED_MS = 1_700_000_000_000;
const nodesCss = readFileSync("src/styles/work-atlas-nodes.css", "utf8");

/** The rule whose selector contains `needle`, and the declarations inside it. */
function ruleBody(needle: string): string {
  const start = nodesCss.indexOf(needle);
  expect(start).toBeGreaterThanOrEqual(0);
  const open = nodesCss.indexOf("{", start);
  expect(open).toBeGreaterThan(start);
  const close = nodesCss.indexOf("}", open);
  expect(close).toBeGreaterThan(open);
  return nodesCss.slice(open, close);
}

/** The Hub's derived summary: 1 of 3 resolved, a 15 s reported estimate. */
function progressSummary(overrides: Partial<ProgressSummary> = {}): ProgressSummary {
  return {
    resolvedSteps: 1,
    totalSteps: 3,
    percentage: 33,
    estimatedRemainingMs: 15_000,
    ...overrides,
  };
}

/** Exactly what the card states for `progressSummary()`. */
const PROGRESS_TEXT = "1/3 · 15s left";

function summary(
  overrides: Partial<SnapshotTaskSummary> & Pick<SnapshotTaskSummary, "id" | "title">,
): SnapshotTaskSummary {
  const { id, title, ...rest } = overrides;
  return {
    id,
    title,
    parentTaskId: null,
    rootTaskId: id,
    depth: 1,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    workspaceId: "general",
    status: "held",
    ownerWorkerId: null,
    createdAtMs: CREATED_MS,
    updatedAtMs: CREATED_MS,
    finishedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    cancelState: null,
    progressSummary: null,
    activityCount: 0,
    subtree: { total: 1, held: 1, queued: 0, dispatched: 0, finished: 0, cancelled: 0 },
    ...rest,
  };
}

function detail(record: SnapshotTaskSummary, overrides: Partial<TaskRecord> = {}): TaskRecord {
  return {
    id: record.id,
    rootTaskId: record.rootTaskId,
    depth: record.depth,
    status: record.status,
    ownerWorkerId: record.ownerWorkerId,
    createdAtMs: record.createdAtMs,
    updatedAtMs: record.updatedAtMs,
    finishedAtMs: record.finishedAtMs,
    claimedWorkerId: record.claimedWorkerId,
    slotId: record.slotId,
    executorKind: record.executorKind,
    claimedAtMs: null,
    cancelState: null,
    cancelReason: null,
    progress: null,
    blockedBy: record.blockedBy,
    resultMarkdown: null,
    resultSha256: null,
    resultRecordedAtMs: null,
    harnessSummary: null,
    activityCount: record.activityCount,
    run: null,
    subtree: record.subtree,
    task: {
      clientRef: null,
      parentTaskId: record.parentTaskId,
      sourceTaskId: record.sourceTaskId,
      dependencies: record.dependencies,
      workspaceId: record.workspaceId,
      tags: [],
      title: record.title,
      prompt: "Work.",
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

const blocker = (taskId: string): BlockingDependency => ({ taskId, status: "queued" });

const WORKER: WorkerRecord = {
  workerId: "wkr_00000000000a",
  online: true,
  revoked: false,
  approval: "approved",
  permissionTier: "worker",
  activeTasks: 1,
  name: "alpha",
  roles: [],
  inventory: null,
  unknownCapabilities: [],
  lastSeenAtMs: CREATED_MS,
};

interface CardOptions {
  readonly density?: AtlasDensity;
  readonly taskDetail?: TaskRecord | null;
  readonly worker?: WorkerRecord;
  readonly filteredOut?: boolean;
}

function renderCard(task: SnapshotTaskSummary, options: CardOptions = {}): HTMLElement {
  const { density = "regular", taskDetail = null, worker = undefined, filteredOut = false } = options;
  const { container } = render(
    <AtlasTaskNode
      task={task}
      x={0}
      y={0}
      selected={false}
      hovered={false}
      dragging={false}
      dimmed={false}
      filteredOut={filteredOut}
      density={density}
      worker={worker}
      taskDetail={taskDetail}
      onHover={() => undefined}
      onSelect={() => undefined}
    />,
  );
  return container.querySelector(".atlas-node") as HTMLElement;
}

const card = renderCard;

/** Render several cards together, so layer counts can be compared across states. */
function renderCards(tasks: readonly SnapshotTaskSummary[]): HTMLElement[] {
  const { container } = render(
    <>
      {tasks.map((task) => (
        <AtlasTaskNode
          key={task.id}
          task={task}
          x={0}
          y={0}
          selected={false}
          hovered={false}
          dragging={false}
          dimmed={false}
          density="regular"
          worker={WORKER}
          taskDetail={null}
          onHover={() => undefined}
          onSelect={() => undefined}
        />
      ))}
    </>,
  );
  return Array.from(container.querySelectorAll(".atlas-node")) as HTMLElement[];
}

const signalRow = (node: HTMLElement): HTMLElement | null =>
  node.querySelector(".atlas-node-signal-row");
const signal = (node: HTMLElement): string | null =>
  node.querySelector(".atlas-node-signal-text")?.textContent ?? null;
const signalTone = (node: HTMLElement): string | null =>
  signalRow(node)?.getAttribute("data-tone") ?? null;
const segments = (node: HTMLElement): HTMLElement[] =>
  Array.from(node.querySelectorAll(".atlas-node-step")) as HTMLElement[];
const progressbar = (node: HTMLElement): HTMLElement | null =>
  node.querySelector('[role="progressbar"]') as HTMLElement | null;
const indicators = (node: HTMLElement): HTMLElement[] =>
  Array.from(node.querySelectorAll(".atlas-node-indicator")) as HTMLElement[];

afterEach(cleanup);

describe("Board Task card skeleton", () => {
  it("renders the same fixed four-part structure for every state at equal size", () => {
    const cards = renderCards([
      summary({ id: "s-held", title: "Held task", status: "held" }),
      summary({ id: "s-queued", title: "Queued task", status: "queued" }),
      summary({
        id: "s-dispatched",
        title: "Dispatched task",
        status: "dispatched",
        progressSummary: progressSummary(),
      }),
      summary({ id: "s-finished", title: "Ended task", status: "finished" }),
      summary({ id: "s-cancelled", title: "Cancelled task", status: "cancelled" }),
    ]);
    expect(cards).toHaveLength(5);

    for (const node of cards) {
      // Micro-meta, title, one signal line, then the footer — in that order.
      expect(Array.from(node.children).map((child) => child.className)).toEqual([
        "atlas-node-meta-row",
        "atlas-node-title",
        "atlas-node-signal-row",
        "atlas-node-footer",
      ]);
      // The footprint never changes between states.
      expect(node.style.width).toBe(`${NODE_WIDTH}px`);
      expect(node.style.height).toBe(`${NODE_HEIGHT}px`);
    }
  });

  it("carries exactly one status indicator per card and no status-badge pill", () => {
    const cards = renderCards([
      summary({ id: "i-held", title: "Held", status: "held" }),
      summary({ id: "i-queued", title: "Queued", status: "queued" }),
      summary({
        id: "i-dispatched",
        title: "Dispatched",
        status: "dispatched",
        progressSummary: progressSummary(),
      }),
      summary({ id: "i-finished", title: "Ended", status: "finished" }),
      summary({ id: "i-cancelled", title: "Cancelled", status: "cancelled" }),
    ]);

    for (const node of cards) {
      expect(indicators(node)).toHaveLength(1);
      expect(indicatorStatus(node)).toBe(node.getAttribute("data-status"));
      // The old bordered status pill (and the status rail) never render.
      expect(node.querySelector(".status-badge")).toBeNull();
    }
  });

  it("clamps the title to two lines and keeps the full title in its tooltip", () => {
    const titleRule = ruleBody("\n.atlas-node-title {");
    expect(titleRule).toContain("-webkit-line-clamp: 2");

    const long = "A very long title ".repeat(8).trim();
    const node = card(
      summary({ id: "long", title: long, status: "dispatched", progressSummary: progressSummary() }),
    );
    expect(node.querySelector(".atlas-node-title")).toHaveTextContent(long);
    expect(node.querySelector(".atlas-node-title")).toHaveAttribute("title", long);
  });

  it("shows compact relation chips for a subtree and sibling dependencies", () => {
    const parent = card(
      summary({
        id: "p1",
        title: "Parent",
        dependencies: ["d1", "d2"],
        subtree: { total: 4, held: 1, queued: 1, dispatched: 1, finished: 1, cancelled: 0 },
        blockedBy: [],
      }),
    );
    const subtreeBadge = parent.querySelector(".atlas-node-descendants") as HTMLElement;
    expect(subtreeBadge).not.toBeNull();
    expect(subtreeBadge.textContent).toContain("3");
    // The GitBranch glyph, not an ambiguous text character.
    expect(subtreeBadge.querySelector("svg")).not.toBeNull();
    const deps = parent.querySelector(".atlas-node-deps") as HTMLElement;
    expect(deps.textContent).toContain("dep");
    expect(deps.textContent).toContain("2");
    expect(parent.getAttribute("aria-label")).toContain("3 descendants");
    expect(parent.getAttribute("aria-label")).toContain("2 dependencies");

    const leaf = card(summary({ id: "l1", title: "Leaf" }));
    expect(leaf.querySelector(".atlas-node-descendants")).toBeNull();
    expect(leaf.querySelector(".atlas-node-deps")).toBeNull();
  });

  it("states the last Hub write as a tabular relative age in the micro-meta row", () => {
    const node = card(summary({ id: "t1", title: "Recent", updatedAtMs: Date.now() - 240_000 }));
    const time = node.querySelector(".atlas-node-time") as HTMLElement;
    expect(time).not.toBeNull();
    expect(time.textContent).toContain("4m ago");
    expect(time).toHaveClass("tabular");
  });
});

/** The status the single indicator is keyed to (via its data-status hook). */
function indicatorStatus(node: HTMLElement): string | null {
  return indicators(node)[0]?.getAttribute("data-status") ?? null;
}

describe("Board Task card signal row", () => {
  it("draws a segmented bar with one segment per reported step for a dispatched claim", () => {
    const node = card(
      summary({
        id: "d1",
        title: "Dispatched",
        status: "dispatched",
        claimedWorkerId: WORKER.workerId,
        slotId: "slot-2",
        executorKind: "claude",
        progressSummary: progressSummary(),
      }),
      { worker: WORKER },
    );

    expect(signal(node)).toBe(PROGRESS_TEXT);
    expect(signalTone(node)).toBe("progress");

    const cells = segments(node);
    expect(cells).toHaveLength(3);
    expect(cells.map((cell) => cell.getAttribute("data-state"))).toEqual([
      "filled",
      "next",
      "pending",
    ]);

    const bar = progressbar(node);
    expect(bar).not.toBeNull();
    expect(bar).toHaveAttribute("aria-valuemax", "3");
    expect(bar).toHaveAttribute("aria-valuenow", "1");
    expect(bar?.getAttribute("aria-valuetext")).toContain("1 of 3 steps resolved");

    // Indicator → segmented bar → counts text, all on the signal line.
    const indicator = indicators(node)[0];
    const textEl = node.querySelector(".atlas-node-signal-text") as HTMLElement;
    expect(
      indicator.compareDocumentPosition(node.querySelector(".atlas-node-signal-row") as HTMLElement) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      (bar as HTMLElement).compareDocumentPosition(textEl) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("pulses the dispatched indicator and mentions no progress-report bar when unreported", () => {
    const node = card(
      summary({
        id: "d2",
        title: "Claimed, nothing reported",
        status: "dispatched",
        claimedWorkerId: WORKER.workerId,
      }),
      { worker: WORKER },
    );
    expect(signal(node)).toBe("No progress reported");
    expect(signalTone(node)).toBe("missing");
    expect(node.querySelector(".atlas-node-indicator-pulse")).not.toBeNull();
    // No report means no segmented bar at all.
    expect(progressbar(node)).toBeNull();
    expect(segments(node)).toHaveLength(0);
  });

  it("draws an empty track and no segments for an accepted empty plan", () => {
    const node = card(
      summary({
        id: "d3",
        title: "Empty plan",
        status: "dispatched",
        progressSummary: progressSummary({
          resolvedSteps: 0,
          totalSteps: 0,
          percentage: null,
          estimatedRemainingMs: null,
        }),
      }),
    );
    expect(segments(node)).toHaveLength(0);
    expect(progressbar(node)).toHaveAttribute("data-empty", "true");
    expect(progressbar(node)).toHaveAttribute("aria-valuetext", "Empty plan");
    expect(signal(node)).toBe("0/0 · —");
  });

  it("keeps an unreported estimate out of the line, never a fabricated countdown", () => {
    const node = card(
      summary({
        id: "d4",
        title: "No estimate",
        status: "dispatched",
        progressSummary: progressSummary({ estimatedRemainingMs: null }),
      }),
    );
    expect(signal(node)).toBe("1/3 · —");
  });

  it("states the blocking count while held in an amber callout", () => {
    const two = card(
      summary({
        id: "h1",
        title: "Held on two",
        status: "held",
        blockedBy: [blocker("d1"), blocker("d2")],
      }),
    );
    expect(signal(two)).toBe("Waiting on 2 tasks");
    expect(signalTone(two)).toBe("held");
    expect(two.querySelector(".atlas-node-held-pill")).not.toBeNull();
    expect(two.querySelector(".atlas-node-held-pill svg")).not.toBeNull();
    expect(progressbar(two)).toBeNull();

    const one = card(
      summary({ id: "h2", title: "Held on one", status: "held", blockedBy: [blocker("d1")] }),
    );
    expect(signal(one)).toBe("Waiting on 1 task");

    const ready = card(summary({ id: "h3", title: "Held, unblocked", status: "held" }));
    expect(signal(ready)).toBe("Ready to run");
  });

  it("states the slot wait while queued", () => {
    const node = card(summary({ id: "q1", title: "Queued", status: "queued" }));
    expect(signal(node)).toBe("Waiting for eligible slot");
    expect(signalTone(node)).toBe("queued");
    expect(progressbar(node)).toBeNull();
  });

  it("states final counts and the Task's own duration for a finished Task, with no bar", () => {
    const node = card(
      summary({
        id: "f1",
        title: "Finished, reported",
        status: "finished",
        finishedAtMs: CREATED_MS + 300_000,
        progressSummary: progressSummary(),
      }),
    );
    expect(signal(node)).toBe("1/3 steps · 5m 00s");
    expect(signalTone(node)).toBe("finished");
    expect(progressbar(node)).toBeNull();
    expect(segments(node)).toHaveLength(0);

    // No terminal stamp and no report: only the honest wording.
    const bare = card(
      summary({ id: "f2", title: "Finished, no report", status: "finished" }),
    );
    expect(signal(bare)).toBe("Handling ended");
    expect(progressbar(bare)).toBeNull();
  });

  it("omits the finished duration entirely when the Task has no terminal timestamp", () => {
    const node = card(
      summary({
        id: "f3",
        title: "Finished, no timestamp",
        status: "finished",
        progressSummary: progressSummary(),
      }),
    );
    expect(signal(node)).toBe("1/3 steps");
    expect(signal(node)).not.toContain("·");
  });

  it("states the cancellation counts and Task-local duration for a cancelled Task, no bar", () => {
    const node = card(
      summary({
        id: "c1",
        title: "Cancelled",
        status: "cancelled",
        updatedAtMs: CREATED_MS + 65_000,
        progressSummary: progressSummary(),
      }),
    );
    expect(signal(node)).toBe("Cancelled at step 1/3 · 1m 05s");
    expect(signalTone(node)).toBe("cancel");
    // A stale report never turns into an unattributed bar.
    expect(progressbar(node)).toBeNull();
    expect(segments(node)).toHaveLength(0);
  });

  it("never renders a Harness line on any card", () => {
    const statuses = ["held", "queued", "dispatched", "finished", "cancelled"] as const;
    for (const status of statuses) {
      const node = card(
        summary({
          id: `x-${status}`,
          title: `${status} task`,
          status,
          executorKind: "claude",
          progressSummary: status === "dispatched" ? progressSummary() : null,
        }),
        { worker: WORKER },
      );
      expect(node.querySelector(".atlas-node-harness")).toBeNull();
      expect(node.textContent ?? "").not.toMatch(/harness/i);
      expect(node.getAttribute("aria-label") ?? "").not.toMatch(/harness/i);
    }
  });
});

describe("Board Task card footer", () => {
  it("states the executor mark, the claim identity, and its presence", () => {
    const node = card(
      summary({
        id: "m1",
        title: "Worker identity",
        status: "dispatched",
        claimedWorkerId: WORKER.workerId,
        slotId: "slot-1",
        executorKind: "claude",
        progressSummary: progressSummary(),
      }),
      { worker: WORKER },
    );

    const footer = node.querySelector(".atlas-node-footer") as HTMLElement;
    expect(footer).not.toBeNull();
    expect(footer.querySelector(".atlas-node-executor")).not.toBeNull();
    expect(footer.querySelector(".atlas-node-worker-name")?.textContent).toBe("alpha");
    const dot = footer.querySelector(".connection-dot") as HTMLElement;
    expect(dot).toHaveAttribute("data-state", "online");

    // Full identity stays reachable in the title and accessible name.
    const claim = footer.querySelector(".atlas-node-claim") as HTMLElement;
    expect(claim.getAttribute("title")).toContain("Worker alpha — online");
    expect(claim.getAttribute("title")).toContain("slot-1");
    expect(node.getAttribute("aria-label")).toContain("Worker alpha — online");
  });

  it("keeps the full Worker ID in the accessible name when no display name exists", () => {
    const task = summary({
      id: "m2",
      title: "Anonymous worker",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
    });
    const unnamed: WorkerRecord = { ...WORKER, name: null };
    const node = card(task, { worker: unnamed });
    expect(node.querySelector(".atlas-node-worker-name")?.textContent).toBe("Worker 0000a");
    expect(node.getAttribute("aria-label")).toContain(`Worker ${WORKER.workerId}`);
  });

  it("shows an offline dot for a claimed Worker whose records say offline", () => {
    const node = card(
      summary({
        id: "m3",
        title: "Offline worker",
        status: "dispatched",
        claimedWorkerId: WORKER.workerId,
      }),
      { worker: { ...WORKER, online: false } },
    );
    expect(node.querySelector(".connection-dot")).toHaveAttribute("data-state", "offline");
    expect(node.getAttribute("aria-label")).toContain("Worker alpha — offline");
  });

  it("hides the open affordance until hover, selection, or focus", () => {
    const node = card(summary({ id: "m4", title: "Arrow", status: "queued" }));
    expect(node.querySelector(".atlas-node-arrow")).not.toBeNull();
    // The reveal is CSS-driven: opacity 0 at rest, 1 on contact.
    const restRule = ruleBody("\n.atlas-node-arrow {");
    expect(restRule).toContain("opacity: 0");
    const hoverRule = ruleBody(".atlas-node:hover .atlas-node-arrow,");
    expect(hoverRule).toContain("opacity: 1");
  });
});

describe("Board Task card hierarchy", () => {
  it("renders terminal states at reduced strength, restoring on contact", () => {
    const terminal = card(summary({ id: "e1", title: "Ended", status: "finished" }));
    expect(terminal).toHaveAttribute("data-terminal", "true");

    const active = card(summary({ id: "e2", title: "Active", status: "dispatched" }));
    expect(active).not.toHaveAttribute("data-terminal");

    // The dimming is a data hook, so tests never assert computed styles.
    expect(nodesCss).toContain('.atlas-node[data-terminal="true"]');
    expect(nodesCss).toContain("opacity: 0.75");
  });

  it("marks a filtered-out card as muted without hiding its title", () => {
    const node = card(summary({ id: "f-out", title: "Other task", status: "held" }), {
      filteredOut: true,
    });
    expect(node).toHaveAttribute("data-filtered", "out");
    // Readable, but out of the tab order and pointer reach.
    expect(node.querySelector(".atlas-node-title")?.textContent).toBe("Other task");
    expect(node).toHaveAttribute("tabindex", "-1");

    const rule = ruleBody('.atlas-node[data-filtered="out"] {');
    expect(rule).toContain("opacity: 0.25");
    expect(rule).toContain("pointer-events: none");
  });

  it("keeps the fixed four-part structure and the segmented bar at compact density", () => {
    const node = card(
      summary({
        id: "z1",
        title: "Compact card",
        status: "dispatched",
        progressSummary: progressSummary(),
      }),
      { density: "compact" },
    );
    expect(node).toHaveAttribute("data-density", "compact");
    expect(node.querySelector(".atlas-node-meta-row")).not.toBeNull();
    expect(node.querySelector(".atlas-node-title")).not.toBeNull();
    expect(node.querySelector(".atlas-node-signal-row")).not.toBeNull();
    expect(node.querySelector(".atlas-node-footer")).not.toBeNull();
    expect(signal(node)).toBe(PROGRESS_TEXT);
    expect(segments(node)).toHaveLength(3);

    const compactTitle = ruleBody('.atlas-node[data-density="compact"] .atlas-node-title {');
    expect(compactTitle).toContain("-webkit-line-clamp: 1");
  });
});

describe("Board Task card accessible name", () => {
  it("keeps 'Handling ended' for a finished Task, never a success verdict", () => {
    const node = card(summary({ id: "a1", title: "Ended task", status: "finished" }));
    const label = node.getAttribute("aria-label") ?? "";
    expect(label).toContain("Handling ended");
    expect(label).not.toMatch(/succeed|success|complete|done\./i);
    // The card may keep the full wording visible on its own signal line.
    expect(node.textContent).toContain("Handling ended");
  });

  it("states Result availability on the outcome line for a finished Task", () => {
    const task = summary({ id: "a2", title: "Ended with result", status: "finished" });
    const node = card(task, {
      taskDetail: detail(task, { resultMarkdown: "# Done", resultSha256: "abc" }),
    });
    expect(signal(node)).toContain("Result available");
    expect(node.getAttribute("aria-label")).toContain("Result available");
    // Still no bar: a Result is a fact, not progress.
    expect(progressbar(node)).toBeNull();
  });

  it("states the cancellation answer in the accessible name from the detail", () => {
    const task = summary({ id: "a3", title: "Cancelled", status: "cancelled" });
    const node = card(task, { taskDetail: detail(task, { cancelState: "confirmed" }) });
    expect(node.getAttribute("aria-label")).toContain("Cancel confirmed");
  });

  it("keeps role, keyboard selection hooks, and the full status label", () => {
    const node = card(
      summary({
        id: "a4",
        title: "Interactive",
        status: "dispatched",
        claimedWorkerId: WORKER.workerId,
        progressSummary: progressSummary(),
      }),
      { worker: WORKER },
    );
    expect(node).toHaveAttribute("role", "button");
    expect(node).toHaveAttribute("tabindex", "0");
    expect(node.getAttribute("aria-label")).toContain("— Dispatched");
    expect(node.getAttribute("aria-label")).toContain("Worker alpha — online");
    expect(node).toHaveAttribute("data-task-id", "a4");
    expect(node).toHaveAttribute("data-status", "dispatched");
  });
});
