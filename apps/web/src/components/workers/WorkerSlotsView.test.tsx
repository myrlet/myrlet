import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeSnapshot, makeWorker } from "../../test/fixtures";
import { WorkerSlotsView } from "./WorkerSlotsView";

afterEach(cleanup);

describe("WorkerSlotsView", () => {
  it("renders the Staging rail, compact Worker identity, capacity, slot segments, and non-draggable cards", () => {
    const onSelectTask = vi.fn();
    const onSelectWorker = vi.fn();
    const worker = makeWorker("w_mac", {
      name: "mac-studio",
      online: true,
      activeTasks: 1,
      inventory: {
        slots: 2,
        capabilities: ["gpu"],
        executors: [{ kind: "claude", models: ["claude-sonnet-4"] }],
      },
    });
    const dispatched = makeSnapshot("t_disp", {
      title: "Run integration suite",
      status: "dispatched",
      claimedWorkerId: "w_mac",
      executorKind: "claude",
    });
    const held = makeSnapshot("t_held", {
      title: "Publish artifacts",
      status: "held",
      blockedBy: [{ taskId: "t_disp", status: "dispatched" }],
    });
    const queued = makeSnapshot("t_queue", { title: "Wait for a slot", status: "queued" });

    const { container } = render(
      <WorkerSlotsView
        tasks={[dispatched, held, queued]}
        workers={[worker]}
        selectedTaskId={null}
        selectedWorkerId={null}
        onSelectTask={onSelectTask}
        onSelectWorker={onSelectWorker}
      />,
    );

    expect(screen.getByText("Publish artifacts")).toBeTruthy();
    expect(screen.getByText("Run integration suite")).toBeTruthy();
    expect(screen.getByText("Host")).toBeTruthy();
    expect(screen.getByText("Backend")).toBeTruthy();
    expect(screen.getByText("Model")).toBeTruthy();
    expect(screen.getByText("1/2 running")).toBeTruthy();
    expect(screen.getByText("1 free")).toBeTruthy();

    // Only dispatched Tasks become lane cards; held/queued stay in Staging.
    const laneCards = container.querySelectorAll<HTMLElement>(".slot-task-card-live");
    expect(laneCards.length).toBe(1);
    expect(laneCards[0]?.dataset.taskId).toBe("t_disp");
    expect(screen.queryByText("Slot 2 · Idle")).toBeNull();

    // One small segment per Slot, filled only for the occupied Slot.
    const segments = container.querySelectorAll<HTMLElement>(".worker-slot-segment");
    expect(segments.length).toBe(2);
    expect(Array.from(segments).map((segment) => segment.dataset.state)).toEqual([
      "busy",
      "free",
    ]);

    // Strictly non-draggable invariant.
    const cards = container.querySelectorAll<HTMLElement>("[data-task-id]");
    expect(cards.length).toBe(3);
    for (const card of cards) {
      expect(card.getAttribute("draggable")).toBeNull();
    }

    fireEvent.click(screen.getByText("Run integration suite"));
    expect(onSelectTask).toHaveBeenCalledWith("t_disp");

    fireEvent.click(screen.getByRole("button", { name: /Inspect Worker mac-studio/i }));
    expect(onSelectWorker).toHaveBeenCalledWith("w_mac");
  });

  it("collapses empty Staging to a top strip and states zero running as one quiet line", () => {
    const worker = makeWorker("w_idle", {
      name: "idle-box",
      online: true,
      activeTasks: 0,
      inventory: { slots: 3, capabilities: [], executors: [{ kind: "pi", models: [] }] },
    });

    const { container } = render(
      <WorkerSlotsView
        tasks={[]}
        workers={[worker]}
        selectedTaskId={null}
        selectedWorkerId={null}
        onSelectTask={() => undefined}
        onSelectWorker={() => undefined}
        onPairWorker={() => undefined}
      />,
    );

    const view = container.querySelector<HTMLElement>(".worker-slots-view");
    expect(view?.dataset.stagingEmpty).toBe("true");
    expect(screen.getByText("0 held · 0 queued")).toBeTruthy();
    expect(screen.getByText("All 3 slots idle")).toBeTruthy();
    expect(container.querySelectorAll(".slot-task-card-live").length).toBe(0);

    const segments = container.querySelectorAll<HTMLElement>(".worker-slot-segment");
    expect(segments.length).toBe(3);
    for (const segment of segments) {
      expect(segment.dataset.state).toBe("free");
    }
  });

  it("orders Active Slots numerically by Slot ID, independent of Snapshot order", () => {
    const worker = makeWorker("w_multi", { name: "multi", online: true, activeTasks: 4 });
    // Snapshot order that an unordered wire payload can legitimately produce.
    const tasks = ["slot-3", "slot-1", "slot-4", "slot-2"].map((slotId, index) =>
      makeSnapshot(`t_${index}`, {
        title: `Task in ${slotId}`,
        status: "dispatched",
        claimedWorkerId: "w_multi",
        slotId,
      }),
    );

    const { container } = render(
      <WorkerSlotsView
        tasks={tasks}
        workers={[worker]}
        selectedTaskId={null}
        selectedWorkerId={null}
        onSelectTask={() => undefined}
        onSelectWorker={() => undefined}
      />,
    );

    const labels = () => Array.from(container.querySelectorAll(".slot-task-card-live .slot-task-chip"), card => card.textContent);
    expect(labels()).toEqual([1, 2, 3, 4].map(slot => `Slot ${slot} · Dispatched`));
  });
});
