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
import { formatDuration } from "../../format";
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
    container.querySelector(".atlas-status-pill")?.getAttribute("aria-label") ??
    container.querySelector(".atlas-archive-icon")?.getAttribute("aria-label") ??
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
  it("renders dispatched cards with an avatar pulse, explicit status pill, and accessible label", () => {
    const task = makeSnapshot("task-status", {
      title: "Status marker",
      status: "dispatched",
    });
    const { container } = renderCard(task);
    const pill = container.querySelector(".atlas-status-pill");
    const node = container.querySelector(".atlas-node");

    expect(pill?.getAttribute("data-status")).toBe("dispatched");
    expect(pill?.getAttribute("aria-label")).toBe("Dispatched");
    expect(container.querySelector(".atlas-avatar-pulse")).not.toBeNull();
    expect(node?.getAttribute("aria-label")).toContain("Dispatched");
  });

  it("renders a draft as captured but not released, never as a held execution", () => {
    const task = makeSnapshot("task-draft", {
      title: "Captured idea",
      status: "draft",
    });
    const { container } = renderCard(task);

    // Draft gets its own captured marker; the Held lock and tooltip never appear.
    expect(container.querySelector('.task-card-status[data-status="draft"]')).not.toBeNull();
    expect(container.querySelector('.task-card-status[data-status="held"]')).toBeNull();
    expect(statusName(container)).toBe("Draft");
    expect(textOf(container, ".atlas-node-signal-text")).toBe(
      "Draft · not released for execution",
    );
    // The footer states capture, not a pending Worker claim.
    expect(textOf(container, ".atlas-node-unclaimed")).toBe("Not released");
    expect(container.querySelector(".atlas-node")?.getAttribute("aria-label")).toContain(
      "Draft · not released for execution",
    );
  });

  it("keeps the same facts and compact archive footprint when selected", () => {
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
    expect(facts).toEqual(["Finished", "Stable card", "general 2m 5s"]);
    expect(unselectedNode?.style.width).toBe("264px");
    expect(unselectedNode?.style.height).toBe("74px");
    unselected.unmount();

    const selected = renderCard(task, true);
    const selectedNode = selected.container.querySelector<HTMLElement>(".atlas-node");
    expect(selectedNode?.getAttribute("data-selected")).toBe("true");
    expect(visibleFacts(selected.container)).toEqual(facts);
    expect(selectedNode?.style.width).toBe("264px");
    expect(selectedNode?.style.height).toBe("74px");
  });

  it("moves from Progress counts to compact elapsed archive when the Snapshot finishes", () => {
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
    expect(visibleFacts(view.container)[2]).toBe("3/5 steps");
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
    expect(node?.getAttribute("data-compact-card")).toBe("true");
    expect(visibleFacts(view.container)).toEqual([
      "Finished",
      "Long running",
      "general 3/5 steps 3m 5s",
    ]);
    // No Result excerpt or StepSegments leak back onto the card.
    expect(view.container.querySelector(".atlas-node-document")).toBeNull();
    expect(view.container.querySelector(".atlas-node-steps")).toBeNull();
  });

  it("surfaces activityCount, subtree progress, retry badge, and offline warning from Snapshot while keeping slotId in tooltip", () => {
    const task = makeSnapshot("task-rich", {
      title: "Rich snapshot card",
      status: "dispatched",
      claimedWorkerId: "DWK66XEHX3X2QJ67",
      slotId: "slot-2",
      executorKind: "codex",
      activityCount: 113,
      sourceTaskId: "task-prev",
      subtree: { total: 5, draft: 0, finished: 2, dispatched: 1, queued: 1, held: 1, cancelled: 0 },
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
        worker={makeWorker("DWK66XEHX3X2QJ67", {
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
    expect(container.querySelector(".atlas-node-activity-count")).toBeNull();
    expect(textOf(container, ".atlas-node-offline-pill")).toBe("Worker offline");
  });

  it("never fabricates a cancelled duration and formats a recorded one once", () => {
    const cancelled = makeSnapshot("task-cancelled", {
      title: "Cancelled later",
      status: "cancelled",
      createdAtMs: CREATED_MS,
      // `updatedAtMs` keeps moving after the cancellation; it is not an end stamp.
      updatedAtMs: CREATED_MS + 3 * 86_400_000,
      finishedAtMs: null,
      cancelState: "confirmed",
    });
    const noRecord = renderCard(cancelled);
    expect(visibleFacts(noRecord.container)).toEqual([
      "Cancelled",
      "Cancelled later",
      "general",
    ]);
    expect(textOf(noRecord.container, ".atlas-node-signal-text")).not.toMatch(/\d/);
    noRecord.unmount();

    // A finished Task has a real end stamp and uses the shared formatter.
    const finished = makeSnapshot("task-finished", {
      title: "Finished later",
      status: "finished",
      createdAtMs: CREATED_MS,
      finishedAtMs: CREATED_MS + 305_000,
    });
    const withRecord = renderCard(finished);
    expect(textOf(withRecord.container, ".atlas-node-signal-text")).toBe(
      `general ${formatDuration(CREATED_MS, CREATED_MS + 305_000)}`,
    );
    expect(textOf(withRecord.container, ".atlas-node-signal-text")).toContain("5m 5s");
  });

  it("caps compact metadata at three tokens and omits Space inside one Space", () => {
    const task = makeSnapshot("task-compact-tokens", {
      title: "Compact metadata",
      status: "finished",
      spaceId: "general",
      claimedWorkerId: "wkr_meta",
      createdAtMs: CREATED_MS,
      finishedAtMs: CREATED_MS + 125_000,
      archivedAtMs: CREATED_MS + 130_000,
      progressSummary: { resolvedSteps: 4, totalSteps: 5, percentage: 80 },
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
        worker={makeWorker("wkr_meta", { name: "local" })}
        taskContext={null}
        showSpace={false}
        onHover={NOOP}
        onSelect={NOOP}
      />,
    );

    const tokens = Array.from(container.querySelectorAll(".atlas-meta-token")).map(
      (token) => token.textContent,
    );
    expect(tokens).toHaveLength(3);
    expect(tokens).toContain("4/5 steps");
    expect(tokens).toContain("2m 5s");
    expect(tokens).not.toContain("general");
    // Archived stays a quiet data flag instead of spending a metadata token.
    expect(container.querySelector(".atlas-node")?.getAttribute("data-archived")).toBe("true");
    expect(textOf(container, ".atlas-node-signal-text")).not.toContain("Archived");
  });

  it("exposes truthful Micro-tier Snapshot facts without fabricating missing progress bars", () => {
    const withSteps = makeSnapshot("task-micro-steps", {
      title: "Micro with steps",
      status: "finished",
      executorKind: "codex",
      progressSummary: { resolvedSteps: 4, totalSteps: 5, percentage: 80 },
    });
    const view1 = renderCard(withSteps);
    expect(view1.container.querySelector(".atlas-micro-meter")).not.toBeNull();
    expect(view1.container.querySelector(".atlas-micro-id")?.textContent).toBeTruthy();
    expect(view1.container.querySelector(".atlas-micro-harness")).not.toBeNull();
    view1.unmount();

    const withoutSteps = makeSnapshot("task-micro-no-steps", {
      title: "Micro without steps",
      status: "finished",
      executorKind: null,
      progressSummary: null,
    });
    const view2 = renderCard(withoutSteps);
    expect(view2.container.querySelector(".atlas-micro-meter")).toBeNull();
    expect(view2.container.querySelector(".atlas-micro-harness")).toBeNull();
    expect(view2.container.querySelector(".atlas-micro-id")?.textContent).toBeTruthy();
    view2.unmount();

    const heldBlocked = makeSnapshot("task-micro-held", {
      title: "Held waiting on dep",
      status: "held",
      blockedBy: [{ taskId: "dep-alpha-001", status: "dispatched" }],
    });
    const view3 = renderCard(heldBlocked);
    expect(view3.container.querySelector(".atlas-micro-detail")?.textContent).toContain("Blocked:");
    view3.unmount();

    const cancelledWithSteps = makeSnapshot("task-micro-cancelled", {
      title: "Cancelled after 6/6 steps",
      status: "cancelled",
      cancelState: "uncertain",
      progressSummary: { resolvedSteps: 6, totalSteps: 6, percentage: 100 },
    });
    const view4 = renderCard(cancelledWithSteps);
    expect(view4.container.querySelector(".atlas-micro-meter")).toBeNull();
    expect(view4.container.querySelector(".atlas-cancel-label")?.textContent).toBe("Uncertain");
  });
});
