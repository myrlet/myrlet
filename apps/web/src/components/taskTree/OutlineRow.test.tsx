/**
 * UI-05: the List row's "unfinished" pill counts descendants, not the row
 * itself. The progress cell additionally splits by lifecycle: a terminal Task
 * keeps only its final recorded counts, while an active claim shows counts and
 * meter on one line. There is no whole-Task estimate.
 */

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary, TaskStatus, WorkerRecord } from "../../api/types";
import type { TreeRow } from "../../model/taskTree";
import { makeSnapshot, makeWorker } from "../../test/fixtures";
import { OutlineRow } from "./OutlineRow";

afterEach(cleanup);

const WORKER_ID = "P6T3774FDT74RT75";

function snapshotRow(overrides: Partial<SnapshotTaskSummary> = {}): TreeRow {
  const task = makeSnapshot("task-progress", overrides);
  return {
    task,
    id: task.id,
    parentTaskId: null,
    title: task.title,
    status: task.status,
    depth: 0,
    hasChildren: false,
    childCount: 0,
    expanded: false,
    matchesFilter: true,
    isLastSibling: true,
    ancestorContinuations: [],
    dependencyCount: 0,
    hasSourceTask: false,
  };
}

function renderRow(
  row: TreeRow,
  workerById: ReadonlyMap<string, WorkerRecord> = new Map(),
) {
  return render(
    <OutlineRow
      row={row}
      selected={false}
      workerById={workerById}
      onSelectTask={() => undefined}
      onToggleExpand={() => undefined}
      onCopyId={() => undefined}
      compact={false}
    />,
  );
}

function progressCell(container: HTMLElement): HTMLElement {
  const cell = container.querySelector<HTMLElement>(".list-cell-progress");
  if (cell === null) {
    throw new Error("progress cell not rendered");
  }
  return cell;
}

function queuedParentWithOneChild(): TreeRow {
  const task = makeSnapshot("task-parent", {
    status: "queued",
    title: "Parent",
    subtree: { total: 2, draft: 0, held: 0, queued: 2, dispatched: 0, finished: 0, cancelled: 0 },
  });
  return {
    task,
    id: task.id,
    parentTaskId: null,
    title: task.title,
    status: "queued",
    depth: 0,
    hasChildren: true,
    childCount: 1,
    expanded: true,
    matchesFilter: true,
    isLastSibling: true,
    ancestorContinuations: [],
    dependencyCount: 0,
    hasSourceTask: false,
  };
}

describe("OutlineRow status marker", () => {
  it("renders each List status as an icon-only marker with a status name", () => {
    const labels: Readonly<Record<TaskStatus, string>> = {
      draft: "Draft",
      held: "Held",
      queued: "Queued",
      dispatched: "Dispatched",
      finished: "Finished",
      cancelled: "Cancelled",
    };

    for (const [status, label] of Object.entries(labels) as [TaskStatus, string][]) {
      const { container, unmount } = renderRow(snapshotRow({ status }));
      const badge = container.querySelector(".list-cell-status .status-badge");

      expect(badge?.getAttribute("data-variant")).toBe("icon");
      expect(badge?.getAttribute("role")).toBe("img");
      expect(badge?.getAttribute("aria-label")).toBe(label);
      expect(badge?.getAttribute("title")).toContain(label);
      expect(badge?.textContent).toBe("");
      expect(container.querySelector(".list-cell-status .status-label")).toBeNull();
      expect(container.querySelector(`svg.status-icon[data-status="${status}"]`)).not.toBeNull();
      unmount();
    }
  });
});

describe("OutlineRow subtree summary", () => {
  it("reports one unfinished child, excluding the row itself", () => {
    const { container } = render(
      <OutlineRow
        row={queuedParentWithOneChild()}
        selected={false}
        workerById={new Map()}
        onSelectTask={() => undefined}
        onToggleExpand={() => undefined}
        onCopyId={() => undefined}
        compact={false}
      />,
    );

    const pill = container.querySelector('[data-child-summary="true"]');
    expect(pill?.textContent?.replace(/\s+/g, " ").trim()).toBe("1 subtask · 1 unfinished");
  });
});

describe("OutlineRow terminal progress", () => {
  it("keeps the final counts as static text and drops bar, percent, and estimate", () => {
    const { container } = renderRow(
      snapshotRow({
        status: "finished",
        claimedWorkerId: WORKER_ID,
        slotId: "slot-1",
        executorKind: "claude",
        updatedAtMs: Date.now() - 10 * 60_000,
        progressSummary: {
          resolvedSteps: 4,
          totalSteps: 4,
          percentage: 100,
        },
      }),
    );

    const cell = progressCell(container);
    const text = cell.querySelector(".list-progress-text");
    expect(text?.textContent).toBe("4/4");
    expect(text?.getAttribute("title")).toBe("Final recorded Progress: 4/4 steps");
    expect(cell.querySelector(".list-progress-line")?.textContent).toBe("4/4");
    expect(cell.querySelector(".list-progress-meter")).toBeNull();
    expect(cell.querySelector('[role="progressbar"]')).toBeNull();
    expect(cell.querySelector(".list-progress-age")).toBeNull();
    expect(cell.textContent).not.toContain("%");
    expect(cell.textContent).not.toContain("Est.");
    expect(cell.textContent).not.toContain("0s");
  });

  it("never counts down a cancelled Task's last reported estimate", () => {
    const { container } = renderRow(
      snapshotRow({
        status: "cancelled",
        claimedWorkerId: WORKER_ID,
        cancelState: "confirmed",
        updatedAtMs: Date.now() - 10 * 60_000,
        progressSummary: {
          resolvedSteps: 2,
          totalSteps: 3,
          percentage: 66,
        },
      }),
    );

    const cell = progressCell(container);
    expect(cell.querySelector(".list-progress-text")?.textContent).toBe("2/3");
    expect(cell.querySelector(".list-progress-meter")).toBeNull();
    expect(cell.querySelector(".list-progress-age")).toBeNull();
    expect(cell.textContent).not.toContain("0s");
    expect(cell.textContent).not.toContain("last estimated remaining");
  });

  it("states no report for a claimed terminal Task without inventing an estimate", () => {
    const { container } = renderRow(
      snapshotRow({
        status: "finished",
        claimedWorkerId: WORKER_ID,
        progressSummary: null,
      }),
    );

    const cell = progressCell(container);
    expect(cell.textContent?.trim()).toBe("No progress");
    expect(cell.querySelector(".list-progress-meter")).toBeNull();
    expect(cell.querySelector(".list-progress-age")).toBeNull();
    expect(cell.textContent).not.toContain("Est.");
  });
});

describe("OutlineRow active progress", () => {
  it("puts nonshrinking counts and the meter on one line without an estimate", () => {
    const worker = makeWorker(WORKER_ID);
    const { container } = renderRow(
      snapshotRow({
        status: "dispatched",
        claimedWorkerId: WORKER_ID,
        updatedAtMs: Date.now(),
        progressSummary: {
          resolvedSteps: 2,
          totalSteps: 5,
          percentage: 40,
        },
      }),
      new Map([[WORKER_ID, worker]]),
    );

    const cell = progressCell(container);
    const line = cell.querySelector(".list-progress-line");
    expect(line?.querySelector(".list-progress-text")?.textContent).toBe("2/5");
    expect(line?.querySelector(".list-progress-text")?.getAttribute("title")).toBe(
      "Latest Progress: 2/5 steps",
    );
    expect(line?.querySelector(".list-progress-meter")).not.toBeNull();
    expect(line?.querySelector('[role="progressbar"]')).not.toBeNull();
    expect(line?.textContent).not.toContain("%");
    expect(cell.textContent).not.toContain("%");
    expect(cell.querySelector(".list-progress-age")).toBeNull();
    expect(cell.textContent).not.toContain("Est.");
  });

  it("renders counts and the meter without a whole-Task estimate", () => {
    const worker = makeWorker(WORKER_ID);
    const { container } = renderRow(
      snapshotRow({
        status: "dispatched",
        claimedWorkerId: WORKER_ID,
        updatedAtMs: Date.now(),
        progressSummary: {
          resolvedSteps: 1,
          totalSteps: 3,
          percentage: null,
        },
      }),
      new Map([[WORKER_ID, worker]]),
    );

    const cell = progressCell(container);
    expect(cell.querySelector(".list-progress-text")?.textContent).toBe("1/3");
    expect(cell.querySelector(".list-progress-meter")).not.toBeNull();
    expect(cell.querySelector(".list-progress-age")).toBeNull();
    expect(cell.textContent).not.toContain("—");
  });

  it("states no report for a claimed Task with null progress and shows no ETA", () => {
    const worker = makeWorker(WORKER_ID);
    const { container } = renderRow(
      snapshotRow({
        status: "dispatched",
        claimedWorkerId: WORKER_ID,
        progressSummary: null,
      }),
      new Map([[WORKER_ID, worker]]),
    );

    const cell = progressCell(container);
    expect(cell.textContent?.trim()).toBe("No progress");
    expect(cell.querySelector(".list-progress-age")).toBeNull();
    expect(cell.querySelector(".list-progress-meter")).toBeNull();
  });

  it("renders nothing when an unclaimed Task has no Progress", () => {
    const { container } = renderRow(snapshotRow({ status: "queued" }));

    expect(progressCell(container).textContent?.trim()).toBe("");
  });
});

describe("OutlineRow Worker presence", () => {
  it("states online/offline as text, not only as dot color or tooltip", () => {
    const claimed = snapshotRow({
      status: "dispatched",
      claimedWorkerId: WORKER_ID,
      slotId: "slot-1",
    });

    const online = renderRow(
      claimed,
      new Map([[WORKER_ID, makeWorker(WORKER_ID, { online: true })]]),
    );
    expect(
      online.container.querySelector(".list-worker-chip .visually-hidden")?.textContent,
    ).toBe("Online");
    online.unmount();

    const offline = renderRow(
      claimed,
      new Map([[WORKER_ID, makeWorker(WORKER_ID, { online: false })]]),
    );
    expect(
      offline.container.querySelector(".list-worker-chip .visually-hidden")?.textContent,
    ).toBe("Offline");
  });
});
