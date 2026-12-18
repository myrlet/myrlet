import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeSnapshot, makeWorker } from "../../test/fixtures";
import { ByWorkerCanvas } from "./ByWorkerCanvas";

afterEach(() => {
  cleanup();
  useWorkspaceStore.getState().resetWorkspaceUi();
});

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

describe("ByWorkerCanvas", () => {
  it("renders collapsible Staging bar, horizontal Worker section header, cluster Slots, and non-draggable cards", () => {
    const onSelectTask = vi.fn();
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
      status: "running",
      claimedWorkerId: "w_mac",
      slotId: "slot-1",
      executorKind: "claude",
    });
    const held = makeSnapshot("t_held", {
      title: "Publish artifacts",
      status: "held",
      blockedBy: [{ taskId: "t_disp", status: "running", condition: "finished" as const }],
    });
    const queued = makeSnapshot("t_queue", { title: "Wait for a slot", status: "queued" });

    const { container } = render(
      <ByWorkerCanvas
        tasks={[dispatched, held, queued]}
        workers={[worker]}
        selectedTaskId={null}
        onSelectTask={onSelectTask}
      />,
    );

    // Staging starts collapsed so Workers own the primary viewport.
    const stagingToggle = screen.getByRole("button", { name: /Staging/i });
    expect(stagingToggle.getAttribute("aria-expanded")).toBe("false");
    expect(within(stagingToggle).getByText("1 held · 1 queued")).toBeTruthy();
    expect(screen.queryByText("Publish artifacts")).toBeNull();
    expect(screen.getByText("Run integration suite")).toBeTruthy();
    expect(container.querySelectorAll(".worker-section")).toHaveLength(1);

    // Expanding Staging reveals held and queued task cards.
    fireEvent.click(stagingToggle);
    expect(stagingToggle.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("Publish artifacts")).toBeTruthy();
    expect(screen.getByText("Wait for a slot")).toBeTruthy();

    // Worker header carries identity, single capacity expression, ready harnesses, and active status counts.
    expect(screen.getByText("mac-studio")).toBeTruthy();
    const laneHeader = container.querySelector<HTMLElement>(".worker-lane-header");
    expect(laneHeader).not.toBeNull();
    const lane = within(laneHeader as HTMLElement);
    expect(lane.getByText("1/2 slots")).toBeTruthy();
    expect(lane.getByText("1 free")).toBeTruthy();
    expect(lane.getByRole("img", { name: "Claude ready" })).toBeTruthy();
    expect(lane.getByRole("img", { name: "Pi ready" })).toBeTruthy();
    expect(lane.getByText("1 running")).toBeTruthy();
    expect(lane.getByText("w_mac".slice(-5))).toBeTruthy();
    expect(lane.getByText("Inspect")).toBeTruthy();

    // Cluster summary sits at the top of the view.
    const cluster = container.querySelector<HTMLElement>(".worker-cluster");
    expect(cluster).not.toBeNull();
    expect(within(cluster as HTMLElement).getByText("1/2 slots occupied")).toBeTruthy();

    // Only claimed (running) Tasks become section cards; held/queued stay in Staging.
    const laneCards = container.querySelectorAll<HTMLElement>(".worker-section .slot-task-card[data-status=running]");
    expect(laneCards.length).toBe(1);
    expect(laneCards[0]?.dataset.taskId).toBe("t_disp");
    expect(screen.queryByText("Slot 2 · Idle")).toBeNull();

    const clusterSegments = container.querySelectorAll<HTMLElement>(".worker-cluster [data-slot]");
    expect(Array.from(clusterSegments).map((segment) => segment.dataset.slot)).toEqual(["running", "free"]);

    // Strictly non-draggable invariant.
    const cards = container.querySelectorAll<HTMLElement>("[data-task-id]");
    expect(cards.length).toBe(3);
    for (const card of cards) {
      expect(card.getAttribute("draggable")).toBeNull();
    }

    fireEvent.click(screen.getByText("Run integration suite"));
    expect(onSelectTask).toHaveBeenCalledWith("t_disp", ["t_held", "t_queue", "t_disp"]);

    fireEvent.click(screen.getByRole("button", { name: /Inspect Worker mac-studio/i }));
    expect(useWorkspaceStore.getState().surface).toEqual({ kind: "workers", workerId: "w_mac" });
  });

  it("exposes section jumps only when sections overflow vertically and distinguishes visible states", () => {
    let resize!: () => void;
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: () => void) { resize = callback; }
      observe() {}
      disconnect() {}
    });
    try {
      const workers = [
        makeWorker("alpha", { name: "alpha", activeTasks: 2 }),
        makeWorker("beta", { name: "beta", activeTasks: 0 }),
      ];
      const tasks = [
        makeSnapshot("work", { status: "running", claimedWorkerId: "alpha" }),
        makeSnapshot("parked", { status: "idle", claimedWorkerId: "alpha" }),
      ];
      const view = render(<ByWorkerCanvas tasks={tasks} workers={workers} selectedTaskId={null} onSelectTask={vi.fn()} />);
      const port = view.container.querySelector<HTMLElement>(".worker-sections")!;
      const anchors = port.querySelectorAll<HTMLElement>("[data-lane-anchor]");
      expect(screen.queryByRole("navigation", { name: "Worker sections" })).toBeNull();
      Object.defineProperty(port, "scrollHeight", { value: 900 });
      Object.defineProperty(port, "clientHeight", { value: 400 });
      Object.defineProperty(anchors[0], "offsetTop", { value: 16 });
      Object.defineProperty(anchors[1], "offsetTop", { value: 360 });
      port.scrollTo = vi.fn();
      act(() => resize());
      const nav = screen.getByRole("navigation", { name: "Worker sections" });
      const alphaButton = within(nav).getByRole("button", { name: /alpha · 1 running · 1 idle/ });
      expect(alphaButton).toBeTruthy();
      const betaButton = within(nav).getByRole("button", { name: /beta · 0 running · 0 idle/ });
      fireEvent.click(betaButton);
      expect(port.scrollTo).toHaveBeenCalledWith({ top: 344, left: 0, behavior: "instant" });
      expect(document.activeElement).toBe(anchors[1]);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("omits Staging when empty and collapses an idle worker to its compact header", () => {
    const worker = makeWorker("w_idle", {
      name: "idle-box",
      online: true,
      activeTasks: 0,
      inventory: { slots: 3, capabilities: [], executors: [{ kind: "pi", models: [] }] },
    });

    const { container } = render(
      <ByWorkerCanvas tasks={[]} workers={[worker]} selectedTaskId={null} onSelectTask={() => undefined} />,
    );

    const view = container.querySelector<HTMLElement>(".worker-slots-view");
    expect(view?.dataset.stagingEmpty).toBe("true");
    expect(container.querySelector(".worker-staging-bar")).toBeNull();
    const section = container.querySelector<HTMLElement>(".worker-section");
    expect(section?.dataset.empty).toBe("true");
    expect(container.querySelector(".worker-section-body")).toBeNull();
    const header = within(section as HTMLElement);
    expect(header.getByText("0/3 slots")).toBeTruthy();
    expect(header.getByText("3 free")).toBeTruthy();
    expect(header.getByRole("img", { name: "Pi ready" })).toBeTruthy();
    expect(container.querySelectorAll(".slot-task-card[data-status=running]").length).toBe(0);

    const segments = container.querySelectorAll<HTMLElement>(".worker-cluster [data-slot]");
    expect(segments.length).toBe(1);
    expect(segments[0].style.flexGrow).toBe("3");
    for (const segment of segments) {
      expect(segment.dataset.slot).toBe("free");
    }
  });

  it("keeps occupied Slots authoritative from activeTasks and surfaces outside-view slots cleanly", () => {
    const worker = makeWorker("w_busy", {
      name: "busy-box",
      online: true,
      activeTasks: 5,
      inventory: { slots: 2, capabilities: [], executors: [{ kind: "codex", models: [] }] },
    });

    const { container } = render(
      <ByWorkerCanvas tasks={[]} workers={[worker]} selectedTaskId={null} onSelectTask={() => undefined} />,
    );

    const laneHeader = within(container.querySelector<HTMLElement>(".worker-lane-header") as HTMLElement);
    const cluster = within(container.querySelector<HTMLElement>(".worker-cluster") as HTMLElement);
    expect(laneHeader.getByText("5/2 occupied")).toBeTruthy();
    const notice = container.querySelector<HTMLElement>(".worker-outside-notice");
    expect(notice?.textContent).toContain("5 other occupied slots outside this view");
    expect(cluster.getByText("2/2 slots occupied")).toBeTruthy();

    fireEvent.click(within(notice as HTMLElement).getByRole("button", { name: /Inspect worker/i }));
    expect(useWorkspaceStore.getState().surface).toEqual({ kind: "workers", workerId: "w_busy" });
  });

  it("shows the latest sample with CPU percentage, Memory, Disk, without invented I/O rates", () => {
    const worker = makeWorker("w_metrics", {
      name: "metrics-box",
      online: true,
      activeTasks: 0,
      inventory: { slots: 2, capabilities: [], executors: [{ kind: "claude", models: [] }] },
      metrics: { latest: sampled, freshness: "fresh" },
    });

    render(<ByWorkerCanvas tasks={[]} workers={[worker]} selectedTaskId={null} onSelectTask={() => undefined} />);

    expect(screen.getByText("Container")).toBeTruthy();
    const metrics = screen.getByTitle("CPU 25% · Mem 2 GiB · Disk 25 GiB free");
    expect(Array.from(metrics.children, child => child.textContent)).toEqual(["25%", "2 GiB", "25 GiB free"]);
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
      status: "running",
      claimedWorkerId: "w_stale",
    });

    const { container } = render(
      <ByWorkerCanvas tasks={[dispatched]} workers={[worker]} selectedTaskId={null} onSelectTask={() => undefined} />,
    );

    expect(screen.getByText("Stale")).toBeTruthy();
    expect(screen.getByText("VM")).toBeTruthy();
    expect(container.querySelector(".worker-lane-metric")).toBeNull();
    expect(screen.queryByText(/^R /)).toBeNull();
    expect(screen.queryByText(/^W /)).toBeNull();
  });

  it("keeps an Idle Task in its Worker lane because it still occupies a Slot", () => {
    const worker = makeWorker("w_idle", { name: "idle-box", online: true, activeTasks: 1 });
    const idle = makeSnapshot("t_idle", {
      title: "Between rounds",
      status: "idle",
      claimedWorkerId: "w_idle",
      slotId: "slot-1",
    });
    const { container } = render(
      <ByWorkerCanvas tasks={[idle]} workers={[worker]} selectedTaskId={null} onSelectTask={() => undefined} />,
    );
    const laneCards = container.querySelectorAll<HTMLElement>(".slot-task-card[data-status=idle]");
    expect(laneCards).toHaveLength(1);
    expect(laneCards[0].dataset.taskId).toBe("t_idle");
    expect(container.querySelector(".lane-claims")?.textContent).toBe("1 idle");
    expect(container.querySelector(".worker-lane-header .lane-count")?.textContent).toMatch(/1\/\d+ slots/);
    expect(container.querySelector(".worker-cluster")).not.toBeNull();
  });

  it("keeps a cancelled Task's protected claim in its Worker lane until release", () => {
    const worker = makeWorker("w_protect", { name: "protect-box", online: true, activeTasks: 1 });
    const protectedClaim = makeSnapshot("t_protected", {
      title: "Cancelled but claimed",
      status: "cancelled",
      claimedWorkerId: "w_protect",
      claimReleasedAtMs: null,
      slotId: "slot-1",
    });
    const released = makeSnapshot("t_released", {
      title: "Cancelled and released",
      status: "cancelled",
      claimedWorkerId: "w_protect",
      claimReleasedAtMs: 5_000,
      slotId: "slot-2",
    });
    const { container } = render(
      <ByWorkerCanvas
        tasks={[protectedClaim, released]}
        workers={[worker]}
        selectedTaskId={null}
        onSelectTask={() => undefined}
      />,
    );
    const lane = container.querySelectorAll<HTMLElement>(".slot-task-card");
    expect(Array.from(lane, (card) => card.dataset.taskId)).toEqual(["t_protected"]);
    expect(lane[0].dataset.status).toBe("cancelled");
  });

  it("orders Active Slots numerically by Slot ID, independent of Snapshot order", () => {
    const worker = makeWorker("w_multi", { name: "multi", online: true, activeTasks: 4 });
    // Snapshot order that an unordered wire payload can legitimately produce.
    const tasks = ["slot-3", "slot-1", "slot-4", "slot-2"].map((slotId, index) =>
      makeSnapshot(`t_${index}`, {
        title: `Task in ${slotId}`,
        status: "running",
        claimedWorkerId: "w_multi",
        slotId,
      }),
    );

    const { container } = render(
      <ByWorkerCanvas tasks={tasks} workers={[worker]} selectedTaskId={null} onSelectTask={() => undefined} />,
    );

    const labels = () =>
      Array.from(
        container.querySelectorAll(".slot-task-card[data-status=running] .triage-owner"),
        (card) => card.textContent,
      );
    expect(labels()).toEqual([1, 2, 3, 4].map((slot) => `Slot ${slot}`));
  });
});
