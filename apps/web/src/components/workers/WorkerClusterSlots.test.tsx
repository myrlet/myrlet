import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { makeSnapshot, makeWorker } from "../../test/fixtures";
import {
  buildClusterSlots,
  ClusterSlotSummary,
} from "./WorkerClusterSlots";

afterEach(cleanup);

describe("buildClusterSlots", () => {
  it("counts only online Workers, uses activeTasks as occupancy, and hues by known Executor kind", () => {
    const workers = [
      makeWorker("w_online", { online: true, activeTasks: 2, inventory: { slots: 3, capabilities: [], executors: [] } }),
      makeWorker("w_offline", { online: false, activeTasks: 4, inventory: { slots: 4, capabilities: [], executors: [] } }),
      makeWorker("w_pending", {
        online: true,
        approval: "pending",
        activeTasks: 1,
        inventory: { slots: 2, capabilities: [], executors: [] },
      }),
    ];
    const tasks = [
      makeSnapshot("t_claude", { status: "running", claimedWorkerId: "w_online", executorKind: "claude" }),
      makeSnapshot("t_process", { status: "running", claimedWorkerId: "w_online", executorKind: "process" }),
      makeSnapshot("t_offline", { status: "running", claimedWorkerId: "w_offline", executorKind: "codex" }),
    ];

    const summary = buildClusterSlots(workers, tasks);

    expect(summary.reported).toBe(true);
    expect(summary.totalSlots).toBe(3);
    expect(summary.activeSlots).toBe(2);
    expect(summary.freeSlots).toBe(1);
    expect(summary.kindCounts).toEqual([{ kind: "claude", count: 1 }]);
    // The process Task has no fleet hue and stays neutral.
    expect(summary.otherActive).toBe(1);
    expect(summary.segments).toEqual(["claude", "other", "free"]);
  });

  it("counts Idle claims as occupied Slots and hues them by the claimed Worker", () => {
    const workers = [
      makeWorker("w_online", { online: true, activeTasks: 1, inventory: { slots: 2, capabilities: [], executors: [] } }),
    ];
    // An Idle Task still holds its claim and Slot; capacity must not read it as free.
    const tasks = [makeSnapshot("t_idle", { status: "idle", claimedWorkerId: "w_online", executorKind: "claude" })];
    const summary = buildClusterSlots(workers, tasks);
    expect(summary.activeSlots).toBe(1);
    expect(summary.freeSlots).toBe(1);
    expect(summary.kindCounts).toEqual([{ kind: "claude", count: 1 }]);
  });

  it("never invents capacity when no online Worker reported inventory", () => {
    const summary = buildClusterSlots(
      [makeWorker("w_none", { inventory: null, activeTasks: 3 })],
      [],
    );
    expect(summary.reported).toBe(false);
    expect(summary.totalSlots).toBe(0);
    expect(summary.activeSlots).toBe(0);
    expect(summary.unreportedWorkers).toBe(1);
  });

  it("bounds segment DOM for very large fleets while keeping exact counts", () => {
    const workers = Array.from({ length: 20 }, (_, index) =>
      makeWorker(`w_${index}`, {
        online: true,
        activeTasks: 2,
        inventory: { slots: 40, capabilities: [], executors: [] },
      }),
    );

    const summary = buildClusterSlots(workers, []);

    expect(summary.totalSlots).toBe(800);
    expect(summary.activeSlots).toBe(40);
    const { container } = render(<ClusterSlotSummary workers={workers} tasks={[]} />);
    const bands = container.querySelectorAll<HTMLElement>(".worker-slot-segment");
    expect(Array.from(bands, band => band.style.flexGrow)).toEqual(["40", "760"]);
  });

  it("never counts more occupied Slots than reported capacity", () => {
    const summary = buildClusterSlots(
      [makeWorker("w_over", { online: true, activeTasks: 9, inventory: { slots: 2, capabilities: [], executors: [] } })],
      [],
    );
    expect(summary.activeSlots).toBe(2);
    expect(summary.freeSlots).toBe(0);
  });
});

describe("ClusterSlotSummary", () => {
  it("renders an even segment strip, the active/free read, and non-zero kind counts", () => {
    const workers = [
      makeWorker("w_a", { online: true, activeTasks: 2, inventory: { slots: 4, capabilities: [], executors: [] } }),
    ];
    const tasks = [
      makeSnapshot("t_c", { status: "running", claimedWorkerId: "w_a", executorKind: "claude" }),
      makeSnapshot("t_x", { status: "running", claimedWorkerId: "w_a", executorKind: "codex" }),
    ];

    const { container } = render(<ClusterSlotSummary workers={workers} tasks={tasks} />);

    const segments = container.querySelectorAll<HTMLElement>(".worker-cluster .worker-slot-segment");
    expect(segments.length).toBe(4);
    expect(Array.from(segments).map((segment) => segment.dataset.kind)).toEqual([
      "claude",
      "codex",
      "free",
      "free",
    ]);

    expect(screen.getByText("2/4 slots occupied")).toBeTruthy();
    expect(screen.getByText("2 free")).toBeTruthy();
    expect(screen.getByText("Claude")).toBeTruthy();
    expect(screen.getByText("Codex")).toBeTruthy();
    expect(screen.getByTitle("Claude · 1 occupied").querySelector("img")).toBeTruthy();
    // A zero-count kind is omitted rather than shown as 0.
    expect(screen.queryByText("Pi")).toBeNull();
  });

  it("keeps existing Harness marks mounted when an earlier group grows", () => {
    const tasks = (["claude", "pi", "claude"] as const).map((kind, i) => makeSnapshot(`task-${i}`, {
      status: "idle", claimedWorkerId: "w", executorKind: kind,
    }));
    const summary = (count: number) => <ClusterSlotSummary tasks={tasks.slice(0, count)}
      workers={[makeWorker("w", { activeTasks: count, inventory: { slots: 4, capabilities: [], executors: [] } })]} />;
    const view = render(summary(2));
    const pi = () => view.container.querySelector('.worker-slot-segment[data-kind="pi"] .trail-ant');
    const original = pi();
    expect(original).toBeTruthy();
    view.rerender(summary(3));
    expect(pi()).toBe(original);
    expect(view.container.querySelectorAll('.worker-slot-segment[data-kind="claude"] .trail-ant')).toHaveLength(2);
  });

  it("states missing cluster capacity instead of fabricating a bar", () => {
    const { container } = render(
      <ClusterSlotSummary workers={[makeWorker("w_none", { inventory: null })]} tasks={[]} />,
    );
    expect(screen.getByText("Cluster capacity not reported by online Workers.")).toBeTruthy();
    expect(container.querySelectorAll(".worker-cluster .worker-slot-segment").length).toBe(0);
  });
});
