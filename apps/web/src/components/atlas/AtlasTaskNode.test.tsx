/**
 * Canvas card content regression.
 *
 * The card is Snapshot-only: selecting a Task must not swap in Detail content,
 * and a finished Task must state elapsed time since creation (the Snapshot has
 * no claim stamp) instead of Result prose, step names, an ETA, or Activity
 * evidence that belongs to the Inspector.
 */

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../../api/types";
import { makeSnapshot, makeWorker } from "../../test/fixtures";
import { AtlasTaskNode } from "./AtlasTaskNode";

afterEach(cleanup);

const NOOP = (): void => undefined;
const CREATED_MS = 1_700_000_000_000;

function cardElement(task: SnapshotTaskSummary, selected: boolean) {
  return (
    <AtlasTaskNode
      task={task}
      x={0}
      y={0}
      selected={selected}
      hovered={false}
      dragging={false}
      dimmed={false}
      density="regular"
      worker={undefined}
      taskContext={null}
      onHover={NOOP}
      onSelect={NOOP}
    />
  );
}

function renderCard(task: SnapshotTaskSummary, selected = false) {
  return render(cardElement(task, selected));
}

function textOf(container: HTMLElement, selector: string): string {
  return container.querySelector(selector)?.textContent ?? "";
}

function statusName(container: HTMLElement): string {
  return (
    container.querySelector(".atlas-node-meta-row .status-badge .status-label")?.textContent ??
    container.querySelector(".atlas-node-meta-row .status-badge")?.getAttribute("aria-label") ??
    ""
  );
}

function visibleFacts(container: HTMLElement): readonly string[] {
  return [
    statusName(container),
    textOf(container, ".atlas-node-title"),
    textOf(container, ".atlas-node-signal-text"),
  ];
}

describe("Atlas Task card information allocation", () => {
  it("renders the Canvas status as an icon-only semantic marker with a Chinese accessible name", () => {
    const task = makeSnapshot("task-status", {
      title: "Status marker",
      status: "dispatched",
    });
    const { container } = renderCard(task);
    const badge = container.querySelector(".atlas-node-meta-row .status-badge");
    const node = container.querySelector(".atlas-node");

    expect(badge?.getAttribute("data-variant")).toBe("icon");
    expect(badge?.getAttribute("data-tone")).toBe("dispatched");
    expect(badge?.getAttribute("aria-label")).toBe("已认领");
    expect(container.querySelector(".status-label")).toBeNull();
    expect(container.querySelector('svg.status-icon[data-status="dispatched"]')).not.toBeNull();
    expect(node?.getAttribute("aria-label")).toContain("已认领");
  });

  it("keeps the same facts and footprint when selected", () => {
    const task = makeSnapshot("task-stable", {
      title: "Stable card",
      status: "finished",
      createdAtMs: CREATED_MS,
      finishedAtMs: CREATED_MS + 125_000,
      updatedAtMs: CREATED_MS + 125_000,
      activityCount: 9,
    });

    const unselected = renderCard(task, false);
    const unselectedNode = unselected.container.querySelector<HTMLElement>(".atlas-node");
    const facts = visibleFacts(unselected.container);
    expect(facts).toEqual(["已结束", "Stable card", "历时 2m 05s"]);
    expect(unselectedNode?.style.width).toBe("264px");
    expect(unselectedNode?.style.height).toBe("140px");
    unselected.unmount();

    const selected = renderCard(task, true);
    const selectedNode = selected.container.querySelector<HTMLElement>(".atlas-node");
    expect(selectedNode?.getAttribute("data-selected")).toBe("true");
    expect(visibleFacts(selected.container)).toEqual(facts);
    expect(selectedNode?.style.width).toBe("264px");
    expect(selectedNode?.style.height).toBe("140px");
  });

  it("moves from Progress counts to elapsed time when the Snapshot finishes", () => {
    const dispatched = makeSnapshot("task-running", {
      title: "Long running",
      status: "dispatched",
      createdAtMs: CREATED_MS,
      updatedAtMs: CREATED_MS + 30_000,
      progressSummary: {
        resolvedSteps: 3,
        totalSteps: 5,
        percentage: 60,
      },
    });

    const view = renderCard(dispatched, true);
    expect(visibleFacts(view.container)[2]).toBe("3/5 步");
    // The Harness ETA and any step title stay in the Inspector.
    expect(textOf(view.container, ".atlas-node-signal-text")).not.toContain("15m");
    expect(view.container.querySelector(".atlas-node-document")).toBeNull();

    const finished = {
      ...dispatched,
      status: "finished" as const,
      finishedAtMs: CREATED_MS + 185_000,
      updatedAtMs: CREATED_MS + 185_000,
    };
    view.rerender(cardElement(finished, true));

    const node = view.container.querySelector<HTMLElement>(".atlas-node");
    expect(node?.getAttribute("data-terminal")).toBeNull();
    expect(visibleFacts(view.container)).toEqual([
      "已结束",
      "Long running",
      "3/5 步 · 历时 3m 05s",
    ]);
    // No Result excerpt or StepSegments leak back onto the card.
    expect(view.container.querySelector(".atlas-node-document")).toBeNull();
    expect(view.container.querySelector(".atlas-node-steps")).toBeNull();
  });

  it("surfaces activityCount, subtree progress, retry badge, and offline warning from Snapshot while keeping slotId in tooltip", () => {
    const task = makeSnapshot("task-rich", {
      title: "Rich snapshot card",
      status: "dispatched",
      claimedWorkerId: "wkr_offline",
      slotId: "slot-2",
      executorKind: "codex",
      activityCount: 113,
      sourceTaskId: "task-prev",
      subtree: { total: 5, finished: 2, dispatched: 1, queued: 1, held: 1, cancelled: 0 },
    });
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
        worker={makeWorker("wkr_offline", {
          name: "local",
          online: false,
        })}
        taskContext={null}
        onHover={NOOP}
        onSelect={NOOP}
      />,
    );

    expect(textOf(container, ".atlas-node-descendants")).toBe("2/4");
    expect(textOf(container, ".atlas-node-retry")).toBe("retry");
    expect(container.querySelector(".atlas-node-slot")).toBeNull();
    expect(container.querySelector(".atlas-node-claim")?.getAttribute("title")).toContain("slot-2");
    expect(textOf(container, ".atlas-node-activity-count")).toBe("113 条");
    expect(textOf(container, ".atlas-node-offline-pill")).toBe("Worker 离线");
  });
});
