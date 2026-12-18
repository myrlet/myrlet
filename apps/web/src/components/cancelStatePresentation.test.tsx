/**
 * Cancellation presentation regression tests.
 *
 * `cancelled` is terminal but never proves the Harness process stopped, so the
 * cancellation answer (confirmed / failed / uncertain / unsupported) must stay
 * visible on the summary surfaces rather than behind a collapsed reveal. The
 * Task status markers use the shared icon set: `finished` is a neutral
 * endpoint mark, never a green success check, and `cancelled` is a diagonal
 * cross rather than a verdict-shaped check.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary, SnapshotTaskSummaryFields, TaskStatus } from "../api/types";
import { emptyRoundStats } from "../test/fixtures";
import { AtlasTaskNode } from "./atlas/AtlasTaskNode";

const CREATED_MS = 1_700_000_000_000;

function summary(
  overrides: Partial<SnapshotTaskSummaryFields> &
    Pick<SnapshotTaskSummaryFields, "id" | "title"> & { status?: TaskStatus },
): SnapshotTaskSummary {
  const { id, title, status = "cancelled", ...rest } = overrides;
  return {
    ...rest,
    id,
    parentTaskId: null,
    rootTaskId: id,
    depth: 0,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    spaceId: "general",
    priority: "normal",
    title,
    kind: "execution",
    status,
    createdAtMs: CREATED_MS,
    updatedAtMs: CREATED_MS,
    finishedAtMs: null,
    archivedAtMs: null,
    claimedWorkerId: null,
    claimReleasedAtMs: rest.claimReleasedAtMs ?? null,
    slotId: null,
    executorKind: null,
    cancelState: rest.cancelState ?? null,
    rounds: rest.rounds ?? emptyRoundStats(),
    workerOnline: rest.workerOnline ?? false,
    controlAvailable: rest.controlAvailable ?? false,
    activityCount: 0,
    subtree: { total: 1, draft: 0, held: 0, queued: 0, starting: 0, running: 0, idle: 0, closing: 0, finished: 0, failed: 0, cancelled: 1 },
  };
}

function renderCard(task: SnapshotTaskSummary): HTMLElement {
  const { container } = render(
    <AtlasTaskNode
      task={task}
      x={0}
      y={0}
      selected={false}
      hovered={false}
      dragging={false}
      dimmed={false}
      density="regular"
      worker={undefined}
      onHover={() => undefined}
      onSelect={() => undefined}
    />,
  );
  return container.querySelector(".atlas-node") as HTMLElement;
}

afterEach(cleanup);

describe("cancellation answer stays visible", () => {
  it("names an uncertain cancellation on the Board card pill", () => {
    const node = renderCard(
      summary({ id: "a1", title: "Cancelled", cancelState: "uncertain" }),
    );
    const signal = node.querySelector(".atlas-cancel-label")?.textContent ?? "";
    expect(signal).toBe("Uncertain");
    expect(node.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("Cancel uncertain");
  });

});

describe("terminal Task markers use the neutral icon set", () => {
  it("renders finished as a neutral endpoint mark instead of a success check", () => {
    const node = renderCard(
      summary({ id: "f1", title: "Ended", status: "finished", cancelState: null }),
    );
    const icon = node.querySelector(".task-card-status[data-status=\"finished\"]");

    expect(node.style.width).toBe("320px");
    expect(icon?.getAttribute("aria-label")).toBe("Finished");
    expect(icon?.querySelector("svg")).not.toBeNull();
  });

  it("renders cancelled as a compact card with neutral ban icon and accessible label", () => {
    const node = renderCard(
      summary({ id: "c1", title: "Cancelled", status: "cancelled", cancelState: "confirmed" }),
    );
    const icon = node.querySelector(".task-card-status[data-status=\"cancelled\"]");

    expect(node.style.width).toBe("320px");
    expect(icon?.getAttribute("aria-label")).toBe("Cancelled");
    expect(icon?.querySelector("svg")).not.toBeNull();
  });
});
