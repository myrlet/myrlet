/**
 * Board Task card: a fixed three-layer skeleton.
 *
 * Every card states the same three things in the same places — identity (title
 * plus subtree badge), exactly one line of the core signal for its state, and
 * the labelled status with the claim identity and last Hub write — so scanning
 * the board never jumps. These tests pin that structure, the per-state facts,
 * and the meter rule: only a dispatched claim with a real report draws a bar.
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
  TaskStatus,
  WorkerRecord,
} from "../../api/types";
import { AtlasTaskNode } from "../../components/atlas/AtlasTaskNode";
import type { AtlasDensity } from "../../components/atlas/atlasViewport";
import { resolvedPercent } from "../../components/ProgressMeter";
import { NODE_WIDTH } from "../../components/workAtlasLayout";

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
const PROGRESS_TEXT = "1/3 · 33% · 15s left";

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
    category: "general",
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
      category: record.category,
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

const blocker = (taskId: string, status: TaskStatus = "queued"): BlockingDependency => ({
  taskId,
  status,
});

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

const signal = (node: HTMLElement): string | null =>
  node.querySelector(".atlas-node-signal-text")?.textContent ?? null;
const signalTone = (node: HTMLElement): string | null =>
  node.querySelector(".atlas-node-signal")?.getAttribute("data-tone") ?? null;
const meter = (node: HTMLElement): HTMLElement | null =>
  node.querySelector('[role="progressbar"]') as HTMLElement | null;
const requiredMeter = (node: HTMLElement): HTMLElement => {
  const bar = meter(node);
  expect(bar).not.toBeNull();
  return bar as HTMLElement;
};

afterEach(cleanup);

describe("Board Task card skeleton", () => {
  it("renders the same fixed three-layer structure for every state and at equal height", () => {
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
      // Identity, one core-signal line, then status + claim meta.
      expect(node.querySelectorAll(".atlas-node-head")).toHaveLength(1);
      expect(node.querySelectorAll(".atlas-node-title")).toHaveLength(1);
      expect(node.querySelectorAll(".atlas-node-signal")).toHaveLength(1);
      expect(node.querySelectorAll(".atlas-node-signal-text")).toHaveLength(1);
      expect(node.querySelectorAll(".atlas-node-status")).toHaveLength(1);
      // Direct children are exactly the three layers, in order.
      expect(Array.from(node.children).map((child) => child.className)).toEqual([
        "atlas-node-head",
        "atlas-node-signal",
        "atlas-node-status",
      ]);
      // The footprint never changes between states.
      expect(node.style.width).toBe(`${NODE_WIDTH}px`);
      expect(node.style.height).toBe("140px");
    }
  });

  it("clamps the title to two lines and keeps the full title in its tooltip", () => {
    const titleRule = ruleBody("\n.atlas-node-title {");
    expect(titleRule).toContain("flex: 1 1 auto");
    expect(titleRule).toContain("-webkit-line-clamp: 2");

    const long = "A very long title ".repeat(8).trim();
    const node = card(
      summary({ id: "long", title: long, status: "dispatched", progressSummary: progressSummary() }),
    );
    expect(node.style.width).toBe(`${NODE_WIDTH}px`);
    expect(node.style.height).toBe("140px");
    expect(node.querySelector(".atlas-node-title")).toHaveAttribute("title", long);
  });

  it("shows a compact descendant badge only when the Task owns a subtree", () => {
    const parent = card(
      summary({
        id: "p1",
        title: "Parent",
        subtree: { total: 4, held: 1, queued: 1, dispatched: 1, finished: 1, cancelled: 0 },
      }),
    );
    const badge = parent.querySelector(".atlas-node-descendants") as HTMLElement;
    expect(badge).not.toBeNull();
    expect(badge.textContent).toContain("⑂");
    expect(badge.textContent).toContain("3");
    expect(parent.getAttribute("aria-label")).toContain("3 descendants");

    const leaf = card(summary({ id: "l1", title: "Leaf" }));
    expect(leaf.querySelector(".atlas-node-descendants")).toBeNull();
  });
});

describe("Board Task card core signal", () => {
  it("states the dispatched Progress report verbatim and draws its meter", () => {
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
    expect(node.getAttribute("aria-label")).toContain(PROGRESS_TEXT);

    const bar = requiredMeter(node);
    expect(bar).toHaveAttribute("aria-valuemax", "3");
    expect(bar).toHaveAttribute("aria-valuenow", "1");
    expect(bar.getAttribute("aria-valuetext")).toContain("1 of 3 steps resolved");
    expect(bar.style.getPropertyValue("--progress-value")).toBe("33%");
    // The meter visualises the report text that follows it, before the status row.
    const barEl = requiredMeter(node);
    const textEl = node.querySelector(".atlas-node-signal-text") as HTMLElement;
    const statusEl = node.querySelector(".atlas-node-status") as HTMLElement;
    expect(barEl.compareDocumentPosition(textEl) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(textEl.compareDocumentPosition(statusEl) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("states a missing report for a dispatched claim and draws no meter", () => {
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
    expect(meter(node)).toBeNull();
  });

  it("states the blocking count while held, or readiness when nothing blocks", () => {
    const two = card(
      summary({
        id: "h1",
        title: "Held on two",
        status: "held",
        blockedBy: [blocker("d1"), blocker("d2")],
      }),
    );
    expect(signal(two)).toBe("Held · waiting on 2 tasks");
    expect(signalTone(two)).toBe("held");
    expect(meter(two)).toBeNull();

    const one = card(
      summary({ id: "h2", title: "Held on one", status: "held", blockedBy: [blocker("d1")] }),
    );
    expect(signal(one)).toBe("Held · waiting on 1 task");

    const ready = card(summary({ id: "h3", title: "Held, unblocked", status: "held" }));
    expect(signal(ready)).toBe("Held · ready to run");
  });

  it("states the slot wait while queued", () => {
    const node = card(summary({ id: "q1", title: "Queued", status: "queued" }));
    expect(signal(node)).toBe("Queued · waiting for a slot");
    expect(signalTone(node)).toBe("queued");
    expect(meter(node)).toBeNull();
  });

  it("states compact final counts for a finished Task and draws no meter", () => {
    const reported = card(
      summary({
        id: "f1",
        title: "Finished, reported",
        status: "finished",
        finishedAtMs: CREATED_MS,
        progressSummary: progressSummary({ estimatedRemainingMs: 0 }),
      }),
    );
    expect(signal(reported)).toBe("1/3 done · 0s");
    expect(signalTone(reported)).toBe("finished");
    // No bar without the explicit report label the card no longer draws.
    expect(meter(reported)).toBeNull();

    const bare = card(
      summary({ id: "f2", title: "Finished, no report", status: "finished", finishedAtMs: CREATED_MS }),
    );
    expect(signal(bare)).toBe("Handling ended");
    expect(meter(bare)).toBeNull();
  });

  it("states Result availability for a finished Task with verified information", () => {
    const task = summary({ id: "f3", title: "Finished with a result", status: "finished" });
    const node = card(task, {
      taskDetail: detail(task, { resultMarkdown: "# Done", resultSha256: "abc" }),
    });
    expect(signal(node)).toBe("Result available");
    expect(signalTone(node)).toBe("result");
  });

  it("states the cancellation answer and the same counts the List shows, with no meter", () => {
    const task = summary({
      id: "c1",
      title: "Cancelled",
      status: "cancelled",
      claimedWorkerId: WORKER.workerId,
      progressSummary: progressSummary(),
    });

    const confirmed = card(task, {
      worker: WORKER,
      taskDetail: detail(task, { cancelState: "confirmed" }),
    });
    expect(signal(confirmed)).toBe("Cancel confirmed · 1/3");
    expect(signalTone(confirmed)).toBe("cancel");
    // A stale report must never turn into an unattributed bar.
    expect(meter(confirmed)).toBeNull();

    // Without an authoritative answer the status itself still states the fact,
    // and the counts are still the Hub's own report.
    const stale = card(task, { worker: WORKER });
    expect(signal(stale)).toBe("Cancelled · 1/3");
    expect(meter(stale)).toBeNull();
  });

  it("never renders a Harness line on any card", () => {
    const statuses: readonly TaskStatus[] = ["held", "queued", "dispatched", "finished", "cancelled"];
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

  it("states derived counts only, never a current step or a fabricated estimate", () => {
    const node = card(
      summary({
        id: "d3",
        title: "No invented facts",
        status: "dispatched",
        claimedWorkerId: WORKER.workerId,
        progressSummary: progressSummary(),
      }),
      { worker: WORKER },
    );
    expect(signal(node)).toBe(PROGRESS_TEXT);
    expect(node.querySelector("[data-step]")).toBeNull();
    expect(node.querySelector("[data-eta]")).toBeNull();
    expect(node.textContent).not.toMatch(/\bETA\b/i);
    expect(node.textContent).not.toMatch(/step/i);
  });

  it("keeps an unreported estimate out of the line, never a dash or countdown", () => {
    const base = {
      id: "d4",
      title: "Report variants",
      status: "dispatched" as const,
      claimedWorkerId: WORKER.workerId,
    };
    expect(
      signal(card(summary({ ...base, progressSummary: progressSummary({ estimatedRemainingMs: null }) }))),
    ).toBe("1/3 · 33%");
    expect(
      signal(
        card(
          summary({
            ...base,
            progressSummary: progressSummary({
              resolvedSteps: 0,
              totalSteps: 0,
              percentage: null,
              estimatedRemainingMs: null,
            }),
          }),
        ),
      ),
    ).toBe("0/0");
  });

  it("clamps a malformed summary to a valid meter width", () => {
    expect(resolvedPercent(null)).toBe(0);
    expect(resolvedPercent(progressSummary({ percentage: 140 }))).toBe(100);
    expect(resolvedPercent(progressSummary({ percentage: -20 }))).toBe(0);
    const fallback = card(
      summary({
        id: "d5",
        title: "No percentage",
        status: "dispatched",
        progressSummary: progressSummary({ resolvedSteps: 1, totalSteps: 4, percentage: null }),
      }),
    );
    const bar = requiredMeter(fallback);
    expect(bar.style.getPropertyValue("--progress-value")).toBe("25%");
    expect(bar).toHaveAttribute("aria-valuemax", "4");
  });
});

describe("Board Task card status line", () => {
  it("closes with the status badge, the claim identity, and the last Hub write", () => {
    const updatedAtMs = Date.now() - 42_000;
    const node = card(
      summary({
        id: "m1",
        title: "Worker identity",
        status: "dispatched",
        claimedWorkerId: WORKER.workerId,
        slotId: "slot-1",
        updatedAtMs,
        progressSummary: progressSummary(),
      }),
      { worker: WORKER },
    );

    expect(node.querySelector(".status-badge")).not.toBeNull();
    const workerEl = node.querySelector(".atlas-node-meta-worker") as HTMLElement;
    expect(workerEl.textContent).toBe("alpha");
    expect(node.querySelector(".atlas-node-meta-time")?.textContent).toBe("42s ago");
    expect(node.querySelector(".atlas-node-meta")?.textContent).toContain("•");
    expect(node.querySelector(".atlas-node-meta")?.textContent).toContain("·");

    // Full identity stays reachable in the title and accessible name.
    const metaEl = node.querySelector(".atlas-node-meta") as HTMLElement;
    expect(metaEl.getAttribute("title")).toContain("Worker alpha — online");
    expect(metaEl.getAttribute("title")).toContain("slot-1");
    expect(metaEl.getAttribute("title")).toContain("updated");
    expect(node.getAttribute("aria-label")).toContain("Worker alpha — online");
    expect(node.getAttribute("aria-label")).toContain("Updated 42s ago");
  });

  it("keeps the full Worker ID in the accessible title when no display name exists", () => {
    const task = summary({
      id: "m2",
      title: "Anonymous worker",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
    });
    const unnamed: WorkerRecord = { ...WORKER, name: null };
    const node = card(task, { worker: unnamed });
    expect(node.querySelector(".atlas-node-meta-worker")?.textContent).toBe("Worker 0000a");
    const metaEl = node.querySelector(".atlas-node-meta") as HTMLElement;
    expect(metaEl.getAttribute("title")).toContain(`Worker ${WORKER.workerId}`);
    expect(node.getAttribute("aria-label")).toContain(`Worker ${WORKER.workerId}`);
  });

  it("shows a Worker name untruncated in the DOM text rather than a fixed fraction", () => {
    const name = "a-reasonably-long-worker-name";
    const task = summary({
      id: "m3",
      title: "Long worker",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
    });
    const node = card(task, { worker: { ...WORKER, name } });
    expect(node.querySelector(".atlas-node-meta-worker")?.textContent).toBe(name);
    // The meta line shrinks its Worker chip only when it genuinely cannot fit.
    const metaRule = ruleBody("\n.atlas-node-meta {");
    expect(metaRule).toContain("min-width: 0");
  });

  it("omits the Worker bullet for an unclaimed Task but still states the update time", () => {
    const node = card(summary({ id: "m4", title: "Unclaimed", status: "queued" }));
    expect(node.querySelector(".atlas-node-meta-worker")).toBeNull();
    expect(node.querySelector(".atlas-node-meta-bullet")).toBeNull();
    expect(node.querySelector(".atlas-node-meta-time")?.textContent).not.toBe("");
  });
});

describe("Board Task card filter state and density", () => {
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

  it("keeps the same three layers and the dispatched meter at compact density", () => {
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
    expect(node.querySelector(".atlas-node-head")).not.toBeNull();
    expect(node.querySelector(".atlas-node-signal-text")?.textContent).toBe(PROGRESS_TEXT);
    expect(node.querySelector(".atlas-node-status")).not.toBeNull();
    expect(meter(node)).not.toBeNull();

    const compactTitle = ruleBody('.atlas-node[data-density="compact"] .atlas-node-title {');
    expect(compactTitle).toContain("-webkit-line-clamp: 1");
  });
});
