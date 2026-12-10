import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeSnapshot, makeWorker } from "../../test/fixtures";
import { WorkerSlotsView } from "./WorkerSlotsView";

afterEach(cleanup);

describe("WorkerSlotsView", () => {
  it("renders read-only Staging rail, Worker lanes with labeled Host/Backend/Model, and non-draggable cards", () => {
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

    const { container } = render(
      <WorkerSlotsView
        tasks={[dispatched, held]}
        workers={[worker]}
        selectedTaskId={null}
        selectedWorkerId={null}
        onSelectTask={onSelectTask}
        onSelectWorker={onSelectWorker}
      />,
    );

    expect(screen.getByText("Publish artifacts")).toBeTruthy();
    expect(screen.getByText("Run integration suite")).toBeTruthy();
    expect(screen.getByText("Slot 2 · Idle")).toBeTruthy();
    expect(screen.getByText("Host")).toBeTruthy();
    expect(screen.getByText("Backend")).toBeTruthy();
    expect(screen.getByText("Model")).toBeTruthy();

    // Strictly non-draggable invariant
    const cards = container.querySelectorAll<HTMLElement>("[data-task-id]");
    expect(cards.length).toBe(2);
    for (const card of cards) {
      expect(card.getAttribute("draggable")).toBeNull();
    }

    fireEvent.click(screen.getByText("Run integration suite"));
    expect(onSelectTask).toHaveBeenCalledWith("t_disp");

    fireEvent.click(screen.getByRole("button", { name: /Inspect Worker mac-studio/i }));
    expect(onSelectWorker).toHaveBeenCalledWith("w_mac");
  });
});
