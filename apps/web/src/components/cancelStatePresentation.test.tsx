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

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../api/types";
import { AtlasTaskNode } from "./atlas/AtlasTaskNode";
import { CompletedDock } from "./atlas/CompletedDock";
import { OutlineRow } from "./taskTree/OutlineRow";
import { buildTaskTreeRows } from "../model/taskTree";

const CREATED_MS = 1_700_000_000_000;

function summary(
  overrides: Partial<SnapshotTaskSummary> & Pick<SnapshotTaskSummary, "id" | "title">,
): SnapshotTaskSummary {
  const { id, title, ...rest } = overrides;
  return {
    id,
    parentTaskId: null,
    rootTaskId: id,
    depth: 0,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    workspaceId: "general",
    title,
    status: "cancelled",
    createdAtMs: CREATED_MS,
    updatedAtMs: CREATED_MS,
    finishedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    cancelState: null,
    progressSummary: null,
    activityCount: 0,
    subtree: { total: 1, held: 0, queued: 0, dispatched: 0, finished: 0, cancelled: 1 },
    ...rest,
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
      taskContext={null}
      onHover={() => undefined}
      onSelect={() => undefined}
    />,
  );
  return container.querySelector(".atlas-node") as HTMLElement;
}

afterEach(cleanup);

describe("cancellation answer stays visible", () => {
  it("names an uncertain cancellation on the Board card signal line", () => {
    const node = renderCard(
      summary({ id: "a1", title: "Cancelled", cancelState: "uncertain" }),
    );
    const signal = node.querySelector(".atlas-node-signal-text")?.textContent ?? "";
    expect(signal).toContain("Cancel uncertain");
    expect(node.getAttribute("aria-label")).toContain("Cancel uncertain");
  });

  it("names the cancellation answer in the List status cell", () => {
    const rows = buildTaskTreeRows(
      [summary({ id: "l1", title: "List cancelled", cancelState: "failed" })],
      new Set(),
    );
    const { container } = render(
      <OutlineRow
        row={rows[0]}
        selected={false}
        workerById={new Map()}
        onSelectTask={() => undefined}
        onToggleExpand={() => undefined}
        onCopyId={() => undefined}
        compact={false}
      />,
    );
    expect(container.querySelector(".list-cell-status")?.textContent).toContain(
      "Cancel failed",
    );
  });

});

describe("terminal Task markers use the neutral icon set", () => {
  it("renders finished as a neutral endpoint mark instead of a success check", () => {
    const node = renderCard(
      summary({ id: "f1", title: "Ended", status: "finished", cancelState: null }),
    );
    const badge = node.querySelector(".atlas-node-meta-row .status-badge");
    const icon = node.querySelector('svg.status-icon[data-status="finished"]');

    expect(badge?.getAttribute("data-variant")).toBe("icon");
    expect(badge?.getAttribute("data-tone")).toBe("finished");
    expect(badge?.getAttribute("aria-label")).toBe("已结束");
    expect(badge?.textContent).toBe("");
    expect(icon).not.toBeNull();
    expect(icon?.querySelector("rect")).not.toBeNull();
  });

  it("renders cancelled as a diagonal cross without a verdict-shaped check", () => {
    const node = renderCard(
      summary({ id: "c1", title: "Cancelled", status: "cancelled", cancelState: "confirmed" }),
    );
    const badge = node.querySelector(".atlas-node-meta-row .status-badge");

    expect(badge?.getAttribute("data-variant")).toBe("icon");
    expect(badge?.getAttribute("data-tone")).toBe("cancelled");
    expect(badge?.getAttribute("aria-label")).toBe("已取消");
    expect(badge?.textContent).toBe("");
    expect(
      node.querySelector('svg.status-icon[data-status="cancelled"]'),
    ).not.toBeNull();
  });

  it("keeps the Completed Dock markers icon-only for both terminal states", () => {
    const { container } = render(
      <CompletedDock
        archived={[
          summary({ id: "d1", title: "Ended", status: "finished", cancelState: null }),
          summary({ id: "d2", title: "Cancelled", status: "cancelled", cancelState: "unsupported" }),
        ]}
        selectedTaskId={null}
        onSelectTask={() => undefined}
      />,
    );
    fireEvent.click(container.querySelector(".completed-dock-pill") as HTMLElement);
    const statuses = Array.from(
      container.querySelectorAll(".completed-dock-status .status-badge"),
    ) as HTMLElement[];

    expect(statuses.map((status) => status.getAttribute("aria-label"))).toEqual([
      "已结束",
      "已取消",
    ]);
    expect(statuses.map((status) => status.getAttribute("data-tone"))).toEqual([
      "finished",
      "cancelled",
    ]);
    for (const status of statuses) {
      expect(status.getAttribute("data-variant")).toBe("icon");
      expect(status.textContent).toBe("");
      expect(status.querySelector("svg.status-icon")).not.toBeNull();
    }
  });
});
