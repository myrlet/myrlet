import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../../api/types";
import { formatDuration } from "../../format";

import { makeSnapshot, makeWorker, emptyRoundStats } from "../../test/fixtures";
import type { RoundStats } from "../../api/types";
import { AtlasTaskNode } from "./AtlasTaskNode";

afterEach(cleanup);

const NOOP = (): void => undefined;
const CREATED_MS = 1_700_000_000_000;

/** Derived Round statistics with a reported step count. */
function rounds(completedSteps: number, knownSteps: number): RoundStats {
  return emptyRoundStats({ current: null, observed: 1, settled: 1, completedSteps, knownSteps });
}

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
    container.querySelector(".triage-head > span:nth-child(2)")?.textContent ??
    container.querySelector(".task-card-status")?.getAttribute("aria-label") ??
    ""
  );
}

function visibleFacts(container: HTMLElement): readonly string[] {
  return [
    statusName(container),
    textOf(container, ".triage-title"),
    textOf(container, container.querySelector('[data-status="finished"]') ? ".triage-footer > .truncate" : ".triage-body"),
  ];
}

describe("Atlas Task card information allocation", () => {
  it("renders running cards with a state anchor, explicit status label, and accessible name", () => {
    const task = makeSnapshot("task-status", {
      title: "Status marker",
      status: "running",
    });
    const { container } = renderCard(task);
    const state = container.querySelector(".triage-head > span:nth-child(2)");
    const anchor = container.querySelector(".task-card-status");
    const node = container.querySelector(".triage-open");

    expect(anchor?.getAttribute("data-status")).toBe("running");
    expect(state?.textContent).toBe("Running");
    expect(anchor?.getAttribute("aria-label")).toBe("Running");
    expect(node?.getAttribute("aria-label")).toContain("Running");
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
    expect(textOf(container, ".triage-body")).not.toContain("Not released for execution");
    expect(container.querySelector(".triage-owner")?.textContent).toBe("…");
    expect(container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain(
      "Draft, not released for execution",
    );
  });

  it("keeps the same facts and compact terminal footprint when selected", () => {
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
    expect(facts).toEqual(["Finished", "Stable card", "2m 5s"]);
    expect(unselectedNode?.style.width).toBe("320px");
    expect(unselectedNode?.style.height).toBe("208px");
    unselected.unmount();

    const selected = renderCard(task, true);
    const selectedNode = selected.container.querySelector<HTMLElement>(".atlas-node");
    expect(selectedNode?.getAttribute("data-selected")).toBe("true");
    expect(visibleFacts(selected.container)).toEqual(facts);
    expect(selectedNode?.style.width).toBe("320px");
    expect(selectedNode?.style.height).toBe("208px");
  });

  it("moves from Round step counts to compact elapsed archive when the Snapshot finishes", () => {
    const dispatched = makeSnapshot("task-running", {
      title: "Long running",
      status: "running",
      createdAtMs: CREATED_MS,
      updatedAtMs: CREATED_MS + 30_000,
      rounds: rounds(3, 5),
    });

    const view = renderCard(dispatched, true);
    expect(visibleFacts(view.container)[2]).toBe("3/5 steps");
    // A summary alone cannot identify the current step.
    expect(textOf(view.container, ".triage-body")).not.toContain("15m");
    expect(view.container.querySelector(".atlas-node-document")).toBeNull();
    // A reported plan renders the shared segmented bar, not a percentage.
    expect(view.container.querySelectorAll(".task-card-step")).toHaveLength(5);
    expect(view.container.querySelectorAll('.task-card-step[data-state="next"]')).toHaveLength(0);

    const finished = {
      ...dispatched,
      status: "finished" as const,
      finishedAtMs: CREATED_MS + 185_000,
      updatedAtMs: CREATED_MS + 185_000,
    };
    view.rerender(cardElement(finished, true));

    const node = view.container.querySelector<HTMLElement>(".atlas-node");
    expect(node?.style.height).toBe("208px");
    expect(visibleFacts(view.container)).toEqual([
      "Finished",
      "Long running",
      "3/5 steps · 3m 5s",
    ]);
    // No Result excerpt or StepSegments leak back onto the card, and a
    // terminal Task never shows an active progress frontier.
    expect(view.container.querySelector(".atlas-node-document")).toBeNull();
    expect(view.container.querySelectorAll('.task-card-step[data-state="next"]')).toHaveLength(0);
  });

  it("surfaces activity count, subtree progress, and an offline Worker honestly", () => {
    const task = makeSnapshot("task-rich", {
      title: "Rich snapshot card",
      status: "running",
      claimedWorkerId: "DWK66XEHX3X2QJ67",
      slotId: "slot-2",
      executorKind: "codex",
      activityCount: 113,
      sourceTaskId: "task-prev",
      subtree: { total: 5, draft: 0, finished: 2, starting: 0, running: 0, idle: 0, closing: 0, queued: 1, held: 1, cancelled: 0 },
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
        onHover={NOOP}
        onSelect={NOOP}
      />,
    );


    expect(textOf(container, ".triage-owner")).toBe("local · offline");
    const worker = container.querySelector(".triage-owner");
    expect(worker?.getAttribute("data-kind")).toBe("assigned");
    expect(textOf(container, ".triage-footer")).not.toContain("113 events");

    expect(container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("Slot 2");

    expect(textOf(container, ".triage-body")).toBe("Running · Worker offline");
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
    expect(visibleFacts(noRecord.container)).toEqual(["Cancelled", "Cancelled later", ""]);
    expect(textOf(noRecord.container, ".triage-body")).not.toMatch(/\d/);
    noRecord.unmount();

    // A finished Task has a real end stamp and uses the shared formatter.
    const finished = makeSnapshot("task-finished", {
      title: "Finished later",
      status: "finished",
      createdAtMs: CREATED_MS,
      finishedAtMs: CREATED_MS + 305_000,
    });
    const withRecord = renderCard(finished);
    expect(textOf(withRecord.container, ".triage-footer > .truncate")).toBe(
      formatDuration(CREATED_MS, CREATED_MS + 305_000),
    );
    expect(textOf(withRecord.container, ".triage-footer > .truncate")).toContain("5m 5s");
  });

  it("shows the executor name beside its glyph without a duplicate space label", () => {
    const task = makeSnapshot("task-compact-tokens", {
      title: "Compact metadata",
      executorKind: "claude",
      status: "finished",
      spaceId: "general",
      claimedWorkerId: "wkr_meta",
      createdAtMs: CREATED_MS,
      finishedAtMs: CREATED_MS + 125_000,
      archivedAtMs: CREATED_MS + 130_000,
      rounds: rounds(4, 5),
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
        onHover={NOOP}
        onSelect={NOOP}
      />,
    );

    expect(container.querySelector(".triage-executor")?.textContent).toBe("Claude");
    expect(container.querySelector(".task-card-space")).toBeNull();
    // Archived stays a quiet data flag instead of a visible token.
    expect(container.querySelector(".atlas-node")?.getAttribute("data-archived")).toBe("true");
    expect(container.textContent).not.toContain("Archived");
  });

  it("exposes truthful zoomed-out facts without fabricating missing progress", () => {
    const withSteps = makeSnapshot("task-micro-steps", {
      title: "Micro with steps",
      status: "finished",
      executorKind: "codex",
      rounds: rounds(4, 5),
    });
    const view1 = renderCard(withSteps);
    expect(textOf(view1.container, ".triage-footer")).toContain("4/5 steps");
    expect(view1.container.querySelector(".triage-footer .triage-swap")?.textContent).toBeTruthy();
    expect(view1.container.querySelector(".triage-executor")).not.toBeNull();
    view1.unmount();

    const withoutSteps = makeSnapshot("task-micro-no-steps", {
      title: "Micro without steps",
      status: "finished",
      executorKind: null,
      rounds: emptyRoundStats(),
    });
    const view2 = renderCard(withoutSteps);
    expect(view2.container.querySelector(".task-card-steps")).toBeNull();
    expect(view2.container.querySelector(".triage-executor")).toBeNull();
    expect(view2.container.querySelector(".triage-footer .triage-swap")?.textContent).toBeTruthy();
    view2.unmount();

    const heldBlocked = makeSnapshot("task-micro-held", {
      title: "Held waiting on dep",
      status: "held",
      blockedBy: [{ taskId: "dep-alpha-001", status: "running" }],
    });
    const view3 = renderCard(heldBlocked);
    expect(view3.container.querySelector(".triage-body")?.textContent).toContain("Blocked by");
    view3.unmount();

    const cancelledWithSteps = makeSnapshot("task-micro-cancelled", {
      title: "Cancelled after 6/6 steps",
      status: "cancelled",
      cancelState: "uncertain",
      rounds: rounds(6, 6),
    });
    const view4 = renderCard(cancelledWithSteps);
    expect(view4.container.querySelector(".atlas-cancel-label")?.textContent).toBe("Uncertain");
    expect(view4.container.querySelector('.task-card-step[data-state="next"]')).toBeNull();
  });

  it("does not guess worker preferences before routing is known", () => {
    const task = makeSnapshot("task-pref", {
      title: "Preferred only",
      status: "queued",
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
        worker={undefined}
        onHover={NOOP}
        onSelect={NOOP}
      />,
    );
    expect(container.querySelector(".triage-owner")?.textContent).toBe("…");
    expect(textOf(container, ".triage-body")).toBe("Checking worker availability…");
  });

  it("keeps short Task identity available through the accessible name", () => {
    const task = makeSnapshot("task-identity", { title: "Identity", status: "queued" });
    const { container } = renderCard(task);
    expect(container.textContent).toContain(`#${task.id.slice(-6)}`);
  });

  it("names a finished group without claim, result, or a self-counted subtree", () => {
    const task = makeSnapshot("task-group", {
      kind: "coordination",
      status: "finished",
      title: "Release group",
      subtree: { total: 2, draft: 0, held: 0, queued: 0, starting: 0, running: 0, idle: 0, closing: 0, finished: 1, cancelled: 1 },
    });
    const { container } = renderCard(task);
    const label = container.querySelector(".triage-open")?.getAttribute("aria-label") ?? "";

    expect(statusName(container)).toBe("Group finished");
    expect(container.querySelector(".atlas-node")?.getAttribute("data-kind")).toBe("coordination");
    expect(container.querySelector(".triage-owner")?.textContent).toBe("");
    expect(textOf(container, ".triage-body")).toContain("Every child Task ended");
    expect(label).not.toContain("Unclaimed");
    expect(label).toContain("2 descendants");
    expect(container.textContent).toContain("1 of 2 subtasks finished");
  });

  it("states an empty pending group from the served counts", () => {
    const task = makeSnapshot("task-empty", {
      kind: "coordination",
      status: "pending",
      title: "Empty group",
      subtree: { total: 0, draft: 0, held: 0, queued: 0, starting: 0, running: 0, idle: 0, closing: 0, finished: 0, cancelled: 0 },
    });
    const { container } = renderCard(task);

    expect(statusName(container)).toBe("Group pending");
    expect(textOf(container, ".triage-body")).toContain("No executions in this group");
  });
});
