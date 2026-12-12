import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeSnapshot, makeWorker } from "../../test/fixtures";
import { WorkerSlotsView } from "./WorkerSlotsView";

afterEach(cleanup);

const sampled = {
  sampleSeq: 7,
  sampledAtMs: 1_700_000_000_000,
  acceptedAtMs: 1_700_000_001_000,
  intervalMs: 15_000,
  scope: "container" as const,
  cpu: { usageCores: 2, capacityCores: 8 },
  memory: { usedBytes: 2 * 1024 ** 3, capacityBytes: 16 * 1024 ** 3 },
  disk: {
    totalBytes: 100 * 1024 ** 3,
    availableBytes: 25 * 1024 ** 3,
    readBytesPerSecond: 1536,
    writeBytesPerSecond: 0,
  },
};

describe("WorkerSlotsView", () => {
  it("renders the Staging rail, two-row Worker header, cluster Slots, and non-draggable cards", () => {
    const onSelectTask = vi.fn();
    const onSelectWorker = vi.fn();
    const worker = makeWorker("w_mac", {
      name: "mac-studio",
      online: true,
      activeTasks: 1,
      inventory: {
        slots: 2,
        capabilities: ["gpu"],
        executors: [
          { kind: "claude", models: ["claude-sonnet-4"] },
          { kind: "pi", models: [] },
        ],
      },
      metrics: { latest: null, freshness: "neverReported" },
    });
    const dispatched = makeSnapshot("t_disp", {
      title: "Run integration suite",
      status: "dispatched",
      claimedWorkerId: "w_mac",
      slotId: "slot-1",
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
    expect(screen.getByText("Workers (1)")).toBeTruthy();

    // Row 1: presence dot and name.
    expect(screen.getByText("mac-studio")).toBeTruthy();
    const laneHeader = container.querySelector<HTMLElement>(".worker-lane-header");
    expect(laneHeader).not.toBeNull();
    const lane = within(laneHeader as HTMLElement);
    expect(lane.getByText("1/2 running")).toBeTruthy();
    expect(lane.getByText("1 free")).toBeTruthy();

    // Row 2: short ID plus every reported Executor, not a "Host" claim.
    expect(lane.getByText("w_mac".slice(-5))).toBeTruthy();
    expect(container.textContent).not.toContain("Host");
    expect(lane.getByText("Claude")).toBeTruthy();
    expect(lane.getByText("claude-sonnet-4")).toBeTruthy();
    expect(lane.getByText("Pi")).toBeTruthy();
    expect(lane.getByText("Harness default")).toBeTruthy();

    // Cluster summary sits under the lanes bar.
    const cluster = container.querySelector<HTMLElement>(".worker-cluster");
    expect(cluster).not.toBeNull();
    expect(within(cluster as HTMLElement).getByText("1/2 slots active")).toBeTruthy();

    // Only dispatched Tasks become lane cards; held/queued stay in Staging.
    const laneCards = container.querySelectorAll<HTMLElement>(".slot-task-card-live");
    expect(laneCards.length).toBe(1);
    expect(laneCards[0]?.dataset.taskId).toBe("t_disp");
    expect(screen.queryByText("Slot 2 · Idle")).toBeNull();

    // One small segment per Slot inside the lane header, filled only for the
    // occupied Slot — the cluster strip is a separate, scoped group.
    const laneSegments = container.querySelectorAll<HTMLElement>(
      ".worker-lane-header .worker-slot-segment",
    );
    expect(laneSegments.length).toBe(2);
    expect(Array.from(laneSegments).map((segment) => segment.dataset.state)).toEqual([
      "busy",
      "free",
    ]);

    const clusterSegments = container.querySelectorAll<HTMLElement>(
      ".worker-cluster .worker-slot-segment",
    );
    expect(Array.from(clusterSegments).map((segment) => segment.dataset.kind)).toEqual([
      "claude",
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

    const segments = container.querySelectorAll<HTMLElement>(
      ".worker-lane-header .worker-slot-segment",
    );
    expect(segments.length).toBe(3);
    for (const segment of segments) {
      expect(segment.dataset.state).toBe("free");
    }
  });

  it("keeps occupied Slots authoritative from activeTasks and caps them at capacity", () => {
    const worker = makeWorker("w_busy", {
      name: "busy-box",
      online: true,
      activeTasks: 5,
      inventory: { slots: 2, capabilities: [], executors: [{ kind: "codex", models: [] }] },
    });

    const { container } = render(
      <WorkerSlotsView
        tasks={[]}
        workers={[worker]}
        selectedTaskId={null}
        selectedWorkerId={null}
        onSelectTask={() => undefined}
        onSelectWorker={() => undefined}
      />,
    );

    const laneHeader = within(container.querySelector<HTMLElement>(".worker-lane-header") as HTMLElement);
    const cluster = within(container.querySelector<HTMLElement>(".worker-cluster") as HTMLElement);
    expect(laneHeader.getByText("2/2 running")).toBeTruthy();
    expect(laneHeader.getByText("0 free")).toBeTruthy();
    expect(cluster.getByText("2/2 slots active")).toBeTruthy();
  });

  it("shows the latest sample with CPU percentage, Memory, Disk, and idle I/O rates", () => {
    const worker = makeWorker("w_metrics", {
      name: "metrics-box",
      online: true,
      activeTasks: 0,
      inventory: { slots: 2, capabilities: [], executors: [{ kind: "claude", models: [] }] },
      metrics: { latest: sampled, freshness: "fresh" },
    });

    render(
      <WorkerSlotsView
        tasks={[]}
        workers={[worker]}
        selectedTaskId={null}
        selectedWorkerId={null}
        onSelectTask={() => undefined}
        onSelectWorker={() => undefined}
      />,
    );

    expect(screen.getByText("Container")).toBeTruthy();
    expect(screen.getByText("25%")).toBeTruthy(); // CPU 2 of 8
    expect(screen.getByText("2 GiB")).toBeTruthy(); // Memory used
    expect(screen.getByText("25/100 GiB")).toBeTruthy(); // Disk
    // Idle lanes add sampled throughput, including an observed zero write.
    expect(screen.getByText("R 1.5 KiB/s")).toBeTruthy();
    expect(screen.getByText("W 0 B/s")).toBeTruthy();
    expect(screen.queryByText("Stale")).toBeNull();
  });

  it("labels a stale sample and omits missing facts instead of showing zero", () => {
    const stale = {
      ...sampled,
      scope: "vm" as const,
      cpu: { usageCores: null, capacityCores: null },
      memory: { usedBytes: null, capacityBytes: null },
      disk: {
        totalBytes: null,
        availableBytes: null,
        readBytesPerSecond: null,
        writeBytesPerSecond: null,
      },
    };
    const worker = makeWorker("w_stale", {
      name: "stale-box",
      online: true,
      activeTasks: 1,
      inventory: { slots: 1, capabilities: [], executors: [{ kind: "claude", models: [] }] },
      metrics: { latest: stale, freshness: "stale" },
    });
    const dispatched = makeSnapshot("t_live", {
      title: "Still running",
      status: "dispatched",
      claimedWorkerId: "w_stale",
    });

    const { container } = render(
      <WorkerSlotsView
        tasks={[dispatched]}
        workers={[worker]}
        selectedTaskId={null}
        selectedWorkerId={null}
        onSelectTask={() => undefined}
        onSelectWorker={() => undefined}
      />,
    );

    expect(screen.getByText("Stale")).toBeTruthy();
    expect(screen.getByText("VM")).toBeTruthy();
    expect(container.querySelector(".worker-lane-metric")).toBeNull();
    expect(screen.queryByText(/^R /)).toBeNull();
    expect(screen.queryByText(/^W /)).toBeNull();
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

    const labels = () => Array.from(container.querySelectorAll(".slot-task-chip"), card => card.textContent);
    expect(labels()).toEqual([1, 2, 3, 4].map(slot => `Slot ${slot}`));
  });
});
