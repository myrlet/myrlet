/**
 * Board Task card footer: the one truthful line each card earns.
 *
 * The card keeps a fixed 232x140 footprint in both densities, so the footer is
 * one bounded, explicitly labelled line. These tests assert the fact each Task
 * state shows — the Harness's derived Progress counts, a missing report, a
 * blocking count, a cancellation answer, or Result availability — and that the
 * card never names a current step or invents an estimate the Harness did not
 * report.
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
import { resolvedPercent } from "../../components/ProgressMeter";
import { formatDuration } from "../../format";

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

function card(
  task: SnapshotTaskSummary,
  options: {
    density?: AtlasDensity;
    taskDetail?: TaskRecord | null;
    worker?: WorkerRecord;
  } = {},
): HTMLElement {
  const { density = "regular", taskDetail = null, worker = undefined } = options;
  const { container } = render(
    <AtlasTaskNode
      task={task}
      x={0}
      y={0}
      selected={false}
      hovered={false}
      dragging={false}
      dimmed={false}
      density={density}
      worker={worker}
      taskDetail={taskDetail}
      onHover={() => undefined}
      onSelect={() => undefined}
    />,
  );
  return container.querySelector(".atlas-node") as HTMLElement;
}

const footer = (node: HTMLElement): HTMLElement | null =>
  node.querySelector(".atlas-node-footer");
const label = (node: HTMLElement): string | null =>
  node.querySelector(".atlas-node-progress-label")?.textContent ?? null;
const preview = (node: HTMLElement): string | null =>
  node.querySelector(".atlas-node-progress-text")?.textContent ?? null;

afterEach(cleanup);

const harness = (node: HTMLElement): string | null =>
  node.querySelector(".atlas-node-harness-value")?.textContent ?? null;
const elapsed = (node: HTMLElement): string | null =>
  node.querySelector(".atlas-node-elapsed .tabular")?.textContent ?? null;

describe("Board Task card Harness, elapsed, and Worker identity", () => {
  it("shows the actual claim Harness ahead of the latest Progress report on a dispatched card", () => {
    const task = summary({
      id: "h1",
      title: "Dispatched with a Harness",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      slotId: "slot-2",
      executorKind: "claude",
      progressSummary: progressSummary(),
    });
    const node = card(task, { worker: WORKER });

    // The human Harness label is the kind's label, not a Slot id.
    expect(harness(node)).toBe("Claude Code");
    expect(harness(node)).not.toContain("slot-2");
    expect(preview(node)).toBe(PROGRESS_TEXT);

    // Harness is stated before the report in document order.
    const harnessEl = node.querySelector(".atlas-node-harness") as HTMLElement;
    const footerEl = node.querySelector(".atlas-node-footer") as HTMLElement;
    expect(harnessEl.compareDocumentPosition(footerEl) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(node.getAttribute("aria-label")).toContain("Harness Claude Code");
  });

  it("never infers a Harness from the Slot when the kind is unknown", () => {
    const task = summary({
      id: "h2",
      title: "Dispatched, kind unknown",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      slotId: "slot-4",
      executorKind: null,
      progressSummary: null,
    });
    const node = card(task, { worker: WORKER });

    expect(harness(node)).toBe("Unknown");
    expect(node.querySelector(".atlas-node-harness")?.textContent).not.toContain("slot-4");
    // Unknown is generic Executor wording, never a claimed Harness.
    expect(node.getAttribute("aria-label")).toContain("Executor unknown");
    expect(node.getAttribute("aria-label")).not.toContain("Harness unknown");
  });

  it("keeps a long Harness label intact instead of truncating it", () => {
    // `process` is the shortest shipped label; assert the general rule via CSS:
    // the value wraps rather than ellipsising, at both densities.
    const valueRule = ruleBody(".atlas-node-harness-value {");
    expect(valueRule).toContain("white-space: normal");
    expect(valueRule).not.toContain("text-overflow: ellipsis");

    const task = summary({
      id: "h3",
      title: "Process worker",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      executorKind: "process",
      progressSummary: progressSummary(),
    });
    const node = card(task, { worker: WORKER });
    expect(harness(node)).toBe("Process");
    // Process is a generic Executor, never labelled a Harness.
    expect(node.querySelector(".atlas-node-harness-label")?.textContent).toBe("Executor");
    expect(node.getAttribute("aria-label")).toContain("Executor Process");
  });

  it("shows elapsed time only from a real run start on this card's own dispatched detail", () => {
    const task = summary({
      id: "h4",
      title: "Dispatched with a run",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      executorKind: "codex",
      progressSummary: progressSummary(),
    });
    const startedAtMs = Date.now() - 95_000;
    const withRun = card(task, {
      worker: WORKER,
      taskDetail: detail(task, {
        run: {
          executorKind: "codex",
          model: null,
          sessionId: null,
          startedAtMs,
          endedAtMs: null,
          usage: null,
        },
      }),
    });
    // An unfinished run measures from its real start to now, never an estimate.
    const expected = formatDuration(startedAtMs, Date.now());
    expect(expected).toMatch(/^1m 3[5-9]s$/);
    expect(elapsed(withRun)).toBe(expected);
    expect(withRun.getAttribute("aria-label")).toContain(`Elapsed ${expected}`);

    // No detail / no run start: no elapsed shown, and none is invented.
    expect(elapsed(card(task, { worker: WORKER }))).toBeNull();
    const noStart = card(task, {
      worker: WORKER,
      taskDetail: detail(task, {
        run: {
          executorKind: "codex",
          model: null,
          sessionId: null,
          startedAtMs: null,
          endedAtMs: null,
          usage: null,
        },
      }),
    });
    expect(elapsed(noStart)).toBeNull();
  });

  it("does not turn claim or creation time into elapsed", () => {
    const task = summary({
      id: "h5",
      title: "Dispatched, claim old",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      createdAtMs: CREATED_MS - 90_000,
      progressSummary: progressSummary(),
    });
    // A detail carrying a claim time but no run start still yields no elapsed;
    // the footer states only the report's own counts.
    const node = card(task, {
      worker: WORKER,
      taskDetail: detail(task, { claimedAtMs: CREATED_MS - 60_000 }),
    });
    expect(elapsed(node)).toBeNull();
    expect(preview(node)).toBe(PROGRESS_TEXT);
    expect(node.querySelector("time")).toBeNull();
  });

  it("shows no elapsed for a Task that is not dispatched even with a run start", () => {
    const task = summary({
      id: "h6",
      title: "Finished",
      status: "finished",
      finishedAtMs: CREATED_MS,
      executorKind: "claude",
    });
    const node = card(task, {
      taskDetail: detail(task, {
        run: {
          executorKind: "claude",
          model: null,
          sessionId: null,
          startedAtMs: CREATED_MS - 30_000,
          endedAtMs: CREATED_MS,
          usage: null,
        },
      }),
    });
    // The Harness line belongs to an active claim, so a finished card states
    // neither it nor elapsed; the ended footer priority is preserved.
    expect(harness(node)).toBeNull();
    expect(elapsed(node)).toBeNull();
    expect(preview(node)).toMatch(/^Handling ended /);
  });

  it("keeps the Worker claim secondary and reachable via hover title", () => {
    const task = summary({
      id: "h7",
      title: "Worker identity",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      slotId: "slot-1",
      executorKind: "pi",
    });
    const node = card(task, { worker: WORKER });
    const workerEl = node.querySelector(".atlas-node-worker") as HTMLElement;
    expect(workerEl.textContent).toBe("alpha");
    expect(workerEl.getAttribute("title")).toContain("Worker alpha — online");
    expect(workerEl.getAttribute("title")).toContain("slot-1");
    expect(node.getAttribute("aria-label")).toContain("Worker alpha — online");
    // The Worker name is not the Harness.
    expect(harness(node)).toBe("Pi");
  });

  it("keeps a compact card readable with the Harness and the report counts", () => {
    const task = summary({
      id: "h8",
      title: "Compact Harness card",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      executorKind: "claude",
      progressSummary: progressSummary(),
    });
    const node = card(task, { density: "compact", worker: WORKER });

    expect(harness(node)).toBe("Claude Code");
    expect(preview(node)).toBe(PROGRESS_TEXT);
    // Compact keeps the Harness legible and drops the redundant caption; the
    // secondary Worker claim stays out of the thumbnail.
    const captionRule = ruleBody('.atlas-node[data-density="compact"] .atlas-node-harness-label {');
    expect(captionRule).toContain("display: none");
    const valueRule = ruleBody('.atlas-node[data-density="compact"] .atlas-node-harness-value {');
    expect(valueRule).toContain("font-size: 15px");
    expect(node.querySelector(".atlas-node-worker")).toBeNull();
  });

  it("stays quiet about the Harness for held, queued, and cancelled cards", () => {
    const held = summary({ id: "h9", title: "Held", status: "held" });
    const queued = summary({ id: "h10", title: "Queued", status: "queued" });
    const cancelled = summary({
      id: "h11",
      title: "Cancelled",
      status: "cancelled",
      executorKind: "claude",
    });
    expect(harnessOnCard(held)).toBeNull();
    expect(harnessOnCard(queued)).toBeNull();
    // A cancelled card keeps its cancellation footer and shows no Harness.
    expect(harnessOnCard(cancelled)).toBeNull();
  });

  it("states the derived counts only, never a current step or a fabricated estimate", () => {
    const task = summary({
      id: "h12",
      title: "No invented facts",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      executorKind: "claude",
      progressSummary: progressSummary(),
    });
    const node = card(task, { worker: WORKER });
    expect(preview(node)).toBe(PROGRESS_TEXT);
    expect(node.querySelector("[data-step]")).toBeNull();
    expect(node.querySelector("[data-eta]")).toBeNull();
    expect(node.textContent).not.toMatch(/\bETA\b/i);
    // The card carries no step titles; the summary is counts only.
    expect(node.textContent).not.toMatch(/step/i);
  });

  it("shows quiet facts from the report as reported: zero estimate, unknown estimate, empty plan", () => {
    const base = {
      id: "h13",
      title: "Report variants",
      status: "dispatched" as const,
      claimedWorkerId: WORKER.workerId,
      executorKind: "claude" as const,
    };
    expect(
      preview(card(summary({ ...base, progressSummary: progressSummary({ estimatedRemainingMs: 0 }) }))),
    ).toBe("1/3 · 33% · 0s left");
    // An unreported estimate adds no clause and is never a dash or a countdown.
    expect(
      preview(
        card(summary({ ...base, progressSummary: progressSummary({ estimatedRemainingMs: null }) })),
      ),
    ).toBe("1/3 · 33%");
    // An accepted empty plan is `0/0` with no percentage.
    expect(
      preview(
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

  it("gives the report its own full-width row under its label", () => {
    const task = summary({
      id: "h14",
      title: "Wide report",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      executorKind: "claude",
      progressSummary: progressSummary(),
    });
    const node = card(task, { worker: WORKER });
    const footerEl = footer(node) as HTMLElement;
    const text = node.querySelector(".atlas-node-progress-text") as HTMLElement;

    expect(text.textContent).toBe(PROGRESS_TEXT);
    expect(text.getAttribute("title")).toBeNull();

    // Label and report are stacked rows; there is no separate age line.
    const children = Array.from(footerEl.children).map((el) => el.className);
    expect(children).toEqual(["atlas-node-progress-label", "atlas-node-progress-text"]);
    expect(footerEl).toHaveAttribute("data-labeled", "true");
    expect(footerEl).not.toHaveAttribute("data-dated");

    // The footer stacks vertically in CSS, and the report keeps the full width.
    const footerRule = ruleBody("\n.atlas-node-footer {");
    expect(footerRule).toContain("flex-direction: column");
    const textRule = ruleBody("\n.atlas-node-progress-text {");
    expect(textRule).toContain("width: 100%");
  });

  it("keeps elapsed visibly labelled beside the report counts", () => {
    const task = summary({
      id: "h15",
      title: "Both facts",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      executorKind: "codex",
      progressSummary: progressSummary(),
    });
    const node = card(task, {
      worker: WORKER,
      taskDetail: detail(task, {
        run: {
          executorKind: "codex",
          model: null,
          sessionId: null,
          startedAtMs: Date.now() - 95_000,
          endedAtMs: null,
          usage: null,
        },
      }),
    });
    expect(node.querySelector(".atlas-node-elapsed-label")?.textContent).toBe("Elapsed ");
    expect(preview(node)).toBe(PROGRESS_TEXT);
  });

  it("keeps the full Worker ID in the accessible title when no display name exists", () => {
    const task = summary({
      id: "h16",
      title: "Anonymous worker",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      executorKind: "claude",
    });
    const unnamed: WorkerRecord = { ...WORKER, name: null };
    const node = card(task, { worker: unnamed });
    // The visible chip is shortened...
    expect(node.querySelector(".atlas-node-worker")?.textContent).toBe("Worker 0000a");
    // ...but the accessible title and label carry the full ID.
    const workerEl = node.querySelector(".atlas-node-worker") as HTMLElement;
    expect(workerEl.getAttribute("title")).toContain(`Worker ${WORKER.workerId}`);
    expect(node.getAttribute("aria-label")).toContain(`Worker ${WORKER.workerId}`);
  });
});

function harnessOnCard(task: SnapshotTaskSummary): string | null {
  const node = card(task);
  return node.querySelector(".atlas-node-harness") === null ? null : harness(node);
}

describe("Board Task card footer", () => {
  it("labels a regular Progress report and keeps Worker, context, and parent counts", () => {
    const task = summary({
      id: "t1",
      title: "Ship the ledger sync",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      slotId: "s1",
      executorKind: "claude",
      progressSummary: progressSummary(),
      subtree: { total: 3, held: 0, queued: 0, dispatched: 2, finished: 1, cancelled: 0 },
    });
    const node = card(task, { worker: WORKER });

    expect(label(node)).toBe("Progress");
    expect(preview(node)).toBe(PROGRESS_TEXT);
    // Regular density keeps the parent counts and the Worker claim.
    expect(node.querySelector(".atlas-node-summary")?.textContent).toContain("2 subtasks");
    expect(node.querySelector(".atlas-node-worker")).not.toBeNull();
  });

  it("keeps the explicit Progress label and counts in compact density", () => {
    const task = summary({
      id: "t2",
      title: "Compact card",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      progressSummary: progressSummary(),
      subtree: { total: 2, held: 0, queued: 0, dispatched: 2, finished: 0, cancelled: 0 },
    });
    const node = card(task, { density: "compact", worker: WORKER });

    expect(node).toHaveAttribute("data-density", "compact");
    // Footer survives; the summary and Worker claim do not.
    expect(label(node)).toBe("Progress");
    expect(preview(node)).toBe(PROGRESS_TEXT);
    expect(node.querySelector(".atlas-node-summary")).toBeNull();
    expect(node.querySelector(".atlas-node-worker")).toBeNull();
  });

  it("states a missing report for a dispatched Task without Progress", () => {
    const task = summary({
      id: "t3",
      title: "Claimed, nothing reported",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      progressSummary: null,
    });
    const node = card(task, { worker: WORKER });

    // There is no report, so the line is not labelled `Progress`; it states the
    // missing report plainly.
    expect(label(node)).toBeNull();
    expect(preview(node)).toBe("No progress reported");
    expect(footer(node)).toHaveAttribute("data-tone", "missing");
  });

  it("shows Result available for a finished Task when verified information is passed", () => {
    const task = summary({
      id: "t4",
      title: "Finished with a result",
      status: "finished",
      finishedAtMs: CREATED_MS,
      progressSummary: progressSummary(),
    });
    const node = card(task, {
      taskDetail: detail(task, { resultMarkdown: "# Done", resultSha256: "abc" }),
    });

    expect(preview(node)).toBe("Result available");
    expect(footer(node)).toHaveAttribute("data-tone", "result");
  });

  it("falls back to the latest report, then the actual finish time, for a finished Task without a Result", () => {
    const reported = summary({
      id: "t5",
      title: "Finished, report only",
      status: "finished",
      finishedAtMs: CREATED_MS,
      progressSummary: progressSummary(),
    });
    const withReport = card(reported, { taskDetail: detail(reported) });
    expect(label(withReport)).toBe("Progress");
    expect(preview(withReport)).toBe(PROGRESS_TEXT);

    const bare = summary({
      id: "t6",
      title: "Finished, no report",
      status: "finished",
      finishedAtMs: CREATED_MS - 60_000,
    });
    const withTime = card(bare, { taskDetail: detail(bare) });
    expect(label(withTime)).toBeNull();
    expect(preview(withTime)).toMatch(/^Handling ended /);
    expect(footer(withTime)).toHaveAttribute("data-tone", "ended");
  });

  it("prefers the confirmed cancellation detail over a stale Progress report", () => {
    const task = summary({
      id: "t7",
      title: "Cancelled Task",
      status: "cancelled",
      claimedWorkerId: WORKER.workerId,
      finishedAtMs: CREATED_MS,
      progressSummary: progressSummary(),
    });
    // The Snapshot alone carries no cancellation answer, and a stale report must
    // not speak for a cancelled Task: the card stays quiet.
    expect(footer(card(task, { worker: WORKER }))).toBeNull();

    const node = card(task, {
      worker: WORKER,
      taskDetail: detail(task, { cancelState: "confirmed" }),
    });
    expect(preview(node)).toBe("Cancel confirmed");
    expect(footer(node)).toHaveAttribute("data-tone", "cancel");
  });

  it("ignores a detail record that belongs to a different Task", () => {
    const task = summary({
      id: "t8",
      title: "Own Task",
      status: "finished",
      finishedAtMs: CREATED_MS,
    });
    const other = summary({ id: "other", title: "Other" });
    const node = card(task, {
      taskDetail: detail(other, { resultMarkdown: "# Stale" }),
    });
    expect(preview(node)).toMatch(/^Handling ended /);
  });

  it("shows a blocking count for held and stays quiet for queued", () => {
    const held = summary({
      id: "t9",
      title: "Held work",
      status: "held",
      blockedBy: [blocker("d1"), blocker("d2")],
    });
    expect(preview(card(held))).toBe("Blocked by 2 tasks");

    const single = summary({
      id: "t10",
      title: "Held on one",
      status: "held",
      blockedBy: [blocker("d1")],
    });
    expect(preview(card(single))).toBe("Blocked by 1 task");

    const queued = summary({ id: "t11", title: "Queued work", status: "queued" });
    expect(footer(card(queued))).toBeNull();

    const unblockedHeld = summary({ id: "t12", title: "Held, unblocked", status: "held" });
    expect(footer(card(unblockedHeld))).toBeNull();
  });

  it("bounds the accessible name instead of embedding report detail", () => {
    const task = summary({
      id: "t13",
      title: "Bounded label",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      progressSummary: progressSummary(),
    });
    const node = card(task, { worker: WORKER });

    const accessible = node.getAttribute("aria-label") ?? "";
    expect(accessible).toContain("Progress reported");
    // The accessible name repeats the same bounded counts, nothing more.
    expect(accessible).toContain(PROGRESS_TEXT);
  });

  it("keeps a long title bounded to the fixed card size", () => {
    const task = summary({
      id: "t14",
      title: "A very long title ".repeat(8).trim(),
      status: "dispatched",
      progressSummary: progressSummary(),
    });
    const node = card(task);
    // Geometry stays fixed; the clamped title and the one-line footer share it.
    expect(node.style.width).toBe("232px");
    expect(node.style.height).toBe("140px");
    expect(node.querySelector(".atlas-node-title")).not.toBeNull();
    expect(preview(node)).toBe(PROGRESS_TEXT);
  });

  it("keeps one line of update at compact but never hides the footer", () => {
    // Compact keeps the report line (it never hides the whole footer), but the
    // `Progress` caption is dropped to protect the title.
    const compactHide = nodesCss.match(
      /\.atlas-node\[data-density="compact"\]\s+\.atlas-node-footer\s*\{[^}]*display:\s*none/,
    );
    expect(compactHide).toBeNull();

    const compactText = ruleBody(
      '.atlas-node[data-density="compact"] .atlas-node-progress-text {',
    );
    expect(compactText).toContain("white-space: nowrap");
    expect(compactText).toContain("text-overflow: ellipsis");
    expect(compactText).not.toContain("-webkit-line-clamp");

    const textRule = ruleBody(".atlas-node-progress-text {");
    expect(textRule).toContain("text-overflow: ellipsis");
  });

  it("draws the supplemental meter under the report without inferring a step", () => {
    const task = summary({
      id: "m1",
      title: "Meter card",
      status: "dispatched",
      claimedWorkerId: WORKER.workerId,
      executorKind: "claude",
      progressSummary: progressSummary(),
    });
    const node = card(task, { worker: WORKER });
    const meter = node.querySelector('[role="progressbar"]') as HTMLElement;

    expect(meter).not.toBeNull();
    expect(meter).toHaveAttribute("aria-valuemin", "0");
    expect(meter).toHaveAttribute("aria-valuemax", "3");
    expect(meter).toHaveAttribute("aria-valuenow", "1");
    expect(meter.getAttribute("aria-valuetext")).toContain("1 of 3 steps resolved");
    expect(meter.style.getPropertyValue("--progress-value")).toBe("33%");
    // The meter follows the report text and precedes the status row.
    const textEl = node.querySelector(".atlas-node-progress-text") as HTMLElement;
    const statusEl = node.querySelector(".atlas-node-status") as HTMLElement;
    expect(textEl.compareDocumentPosition(meter) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(meter.compareDocumentPosition(statusEl) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // Still no step name or invented ETA: the meter is counts only.
    expect(meter.textContent).toBe("");
    expect(node.querySelector("[data-step]")).toBeNull();
  });

  it("draws no unlabelled meter on a cancelled card that speaks only about its cancellation", () => {
    const task = summary({
      id: "m3",
      title: "Cancelled with a stale report",
      status: "cancelled",
      claimedWorkerId: WORKER.workerId,
      progressSummary: progressSummary(),
    });
    // The footer is the cancellation answer, so a bare bar would be unattributed.
    const node = card(task, {
      worker: WORKER,
      taskDetail: detail(task, { cancelState: "confirmed" }),
    });
    expect(footer(node)).toHaveAttribute("data-tone", "cancel");
    expect(node.querySelector('[role="progressbar"]')).toBeNull();
  });

  it("draws no meter when the card has no Progress summary at all", () => {
    const task = summary({ id: "m2", title: "No report", status: "queued" });
    expect(card(task).querySelector('[role="progressbar"]')).toBeNull();
  });

  it("keeps the meter at compact density", () => {
    const task = summary({
      id: "m3",
      title: "Compact meter",
      status: "dispatched",
      progressSummary: progressSummary(),
    });
    const node = card(task, { density: "compact" });
    const meter = node.querySelector('[role="progressbar"]') as HTMLElement;
    expect(meter).not.toBeNull();
    // It is a fixed-height row at both densities, so status stays inside 140px.
    const compactRule = ruleBody(
      '.atlas-node[data-density="compact"] .atlas-node-meter {',
    );
    expect(compactRule).toContain("margin-top");
  });

  it("renders an empty, never-full track for an accepted empty plan", () => {
    const task = summary({
      id: "m4",
      title: "Empty plan",
      status: "dispatched",
      progressSummary: progressSummary({
        resolvedSteps: 0,
        totalSteps: 0,
        percentage: null,
        estimatedRemainingMs: null,
      }),
    });
    const meter = card(task).querySelector('[role="progressbar"]') as HTMLElement;
    expect(meter).toHaveAttribute("aria-valuemax", "0");
    expect(meter).toHaveAttribute("aria-valuenow", "0");
    expect(meter.getAttribute("aria-valuetext")).toBe("Empty plan");
    expect(meter.style.getPropertyValue("--progress-value")).toBe("0%");
  });

  it("clamps a malformed summary to a valid width instead of an invalid one", () => {
    expect(resolvedPercent(null)).toBe(0);
    expect(resolvedPercent(progressSummary({ percentage: 140 }))).toBe(100);
    expect(resolvedPercent(progressSummary({ percentage: -20 }))).toBe(0);
    expect(
      resolvedPercent(
        progressSummary({ resolvedSteps: 0, totalSteps: 0, percentage: null }),
      ),
    ).toBe(0);
    // Falls back to resolved/total only when the percentage is absent.
    const fallback = card(
      summary({
        id: "m5",
        title: "No percentage",
        status: "dispatched",
        progressSummary: progressSummary({ resolvedSteps: 1, totalSteps: 4, percentage: null }),
      }),
    );
    const meter = fallback.querySelector('[role="progressbar"]') as HTMLElement;
    expect(resolvedPercent(progressSummary({ resolvedSteps: 1, totalSteps: 4, percentage: null }))).toBe(25);
    expect(meter.style.getPropertyValue("--progress-value")).toBe("25%");
    expect(meter).toHaveAttribute("aria-valuenow", "1");
    expect(meter).toHaveAttribute("aria-valuemax", "4");
  });

  it("guarantees a visible title line at both densities", () => {
    // The title is not allowed to shrink away under a long report: it keeps its
    // reserved line(s) while the footer yields, so it is never collapse-able.
    const titleRule = ruleBody("\n.atlas-node-title {");
    expect(titleRule).toContain("flex: none");
    expect(titleRule).not.toContain("min-height: 0");

    const compactTitle = ruleBody(
      '.atlas-node[data-density="compact"] .atlas-node-title {',
    );
    expect(compactTitle).toContain("-webkit-line-clamp: 1");

    // The report row keeps a line of its own instead of collapsing to zero.
    const guard = ruleBody(".atlas-node-footer > .atlas-node-progress-text:last-child {");
    expect(guard).toContain("flex: none");
  });
});
