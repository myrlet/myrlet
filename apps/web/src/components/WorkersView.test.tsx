import { useWorkspaceStore } from "../state/useWorkspaceStore";
/**
 * UI-03: a rotated credential is shown once and survives the Worker leaving the
 * active filter.
 *
 * Rotating a credential disconnects the Worker, so an `Online` filter would
 * otherwise empty the master list, drop the selection, unmount the detail
 * canvas, and lose the only copy of the new secret. The selection must follow
 * the full inventory instead. Changing Workers still unmounts the canvas, so
 * the one-time secret is not resurrected later.
 */

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { WorkerRecord } from "../api/types";
import { makeSnapshot, makeWorker, workerDetail } from "../test/fixtures";
import { WorkersView } from "./WorkersView";

afterEach(() => {
  cleanup();
  useWorkspaceStore.getState().resetWorkspaceUi();
});

const ALPHA = makeWorker("Z3WSN42Z2Y8RWWK1", { name: "Alpha" });
const BRAVO = makeWorker("RYVH4HP0V2TM06NP", { name: "Bravo" });
const ROTATED = "cred-rotated-once";

function Harness({ initial }: { readonly initial: readonly WorkerRecord[] }) {
  const [workers, setWorkers] = useState<readonly WorkerRecord[]>(initial);

  return (
    <WorkersView
      workers={workers}
      canManage
      onApproveWorker={async () => undefined}
      onRotateWorker={async (workerId) => {
        setWorkers((current) =>
          current.map((worker) => (worker.workerId === workerId ? { ...worker, online: false } : worker)),
        );
        return { workerId, credential: ROTATED };
      }}
      onRevokeWorker={async () => undefined}
      onUpdateWorker={async (workerId, request) => ({
        workerId,
        permissionTier: request.permissionTier ?? "worker",
        name: request.name ?? null,
        draining: request.draining ?? false,
      })}
      onFetchWorkerDetail={async (workerId) =>
        workerDetail(workers.find((worker) => worker.workerId === workerId) ?? makeWorker(workerId))
      }
      onSelectTask={() => undefined}
      onOpenPairing={() => undefined}
      onCopyText={() => undefined}
    />
  );
}

it("shows draining independently of online status and updates the detail when switching workers", async () => {
  render(<Harness initial={[{ ...ALPHA, draining: true }, BRAVO]} />);
  const alpha = screen.getByRole("option", { name: /Alpha/ });
  expect(within(alpha).getByText("Draining")).toBeTruthy();
  expect(within(alpha).getByText("Online")).toBeTruthy();
  expect(within(screen.getByRole("main")).getByText("Draining")).toBeTruthy();
  fireEvent.click(screen.getByRole("option", { name: /Bravo/ }));
  await waitFor(() => expect(within(screen.getByRole("main")).queryByText("Draining")).toBeNull());
  expect(within(alpha).getByText("Draining")).toBeTruthy();
});

describe("WorkersView one-time credential", () => {
  it("keeps the rotated credential visible under an Online filter and erases it on reselect", async () => {
    const { container } = render(<Harness initial={[ALPHA, BRAVO]} />);
    await act(async () => {
      await Promise.resolve();
    });

    fireEvent.click(screen.getByRole("option", { name: /Bravo/ }));
    await act(async () => {
      await Promise.resolve();
    });
    fireEvent.click(
      within(screen.getByRole("group", { name: "Filter Workers by status" })).getByRole("button", { name: /Online/ }),
    );

    fireEvent.click(screen.getByLabelText("More actions"));
    fireEvent.click(screen.getByText("Rotate credential"));
    fireEvent.click(screen.getByText("Confirm rotate"));

    expect(await screen.findByText("New credential (shown once)")).toBeTruthy();
    expect(screen.getByText(ROTATED)).toBeTruthy();
    // Bravo remains identifiable and selected outside the filter during rotation.
    const pinned = screen.getByRole("option", { name: /Bravo/, selected: true });
    expect(pinned.getAttribute("tabindex")).toBe("0");
    expect(screen.getByRole("button", { name: "Show all" })).toBeTruthy();
    const detail = container.querySelector(".worker-detail");
    expect(detail?.getAttribute("aria-label")).toBe("Bravo details");

    fireEvent.click(
      within(screen.getByRole("group", { name: "Filter Workers by status" })).getByRole("button", { name: /^All/ }),
    );
    fireEvent.click(screen.getByRole("option", { name: /Alpha/ }));
    fireEvent.click(screen.getByRole("option", { name: /Bravo/ }));

    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.queryByText("New credential (shown once)")).toBeNull();
  });

  it("keeps the selection when the only Worker leaves the visible filter", async () => {
    render(<Harness initial={[ALPHA]} />);
    await act(async () => {
      await Promise.resolve();
    });

    fireEvent.click(screen.getByRole("option", { name: /Alpha/ }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Filter Workers by status" })).getByRole("button", { name: /Online/ }),
    );
    fireEvent.click(screen.getByLabelText("More actions"));
    fireEvent.click(screen.getByText("Rotate credential"));
    fireEvent.click(screen.getByText("Confirm rotate"));

    expect(await screen.findByText("New credential (shown once)")).toBeTruthy();
    expect(screen.getByText(ROTATED)).toBeTruthy();
  });

  it("counts a pending Worker only under Pending, never as offline", async () => {
    const pendingWorker = makeWorker("8CTM7GV8J5F68G9W", {
      name: "Pending Box",
      approval: "pending",
      online: true,
    });
    render(<Harness initial={[ALPHA, pendingWorker]} />);
    await act(async () => {
      await Promise.resolve();
    });

    expect(screen.getByRole("button", { name: "Pending 1" })).toBeTruthy();
    // ALPHA is online; the connected-but-unapproved Worker is not offline too.
    expect(screen.queryByText(/offline ·/)).toBeNull();
    expect(
      within(screen.getByRole("group", { name: "Filter Workers by status" }))
        .queryByRole("button", { name: /Offline/ }),
    ).toBeNull();
  });

  it("switches to a matching worker when a manual status filter excludes it", async () => {
    const pendingWorker = makeWorker("8CTM7GV8J5F68G9W", {
      name: "Pending Box",
      approval: "pending",
      online: true,
    });
    render(<Harness initial={[ALPHA, pendingWorker]} />);
    await act(async () => {
      await Promise.resolve();
    });

    fireEvent.click(screen.getByRole("option", { name: /Alpha/ }));
    expect(document.querySelector(".worker-detail")?.getAttribute("aria-label")).toBe("Alpha details");

    fireEvent.click(
      within(screen.getByRole("group", { name: "Filter Workers by status" })).getByRole("button", { name: /Pending/ }),
    );

    expect(document.querySelector(".worker-detail")?.getAttribute("aria-label")).toBe("Pending Box details");
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("option", { name: /Pending Box/ })).toBeTruthy();
  });

  it("supports worker rows, pending filter, claimable queue, and rotation date", async () => {
    const onSelectTask = vi.fn();
    const pendingWorker = makeWorker("8CTM7GV8J5F68G9W", {
      name: "Pending Box",
      approval: "pending",
      online: true,
    });
    const richWorker = makeWorker("XPK2EBP7Z90XX4RY", {
      name: "Build Host",
      activeTasks: 2,
      unknownCapabilities: ["custom.gpu"],
      inventory: {
        slots: 4,
        capabilities: ["git", "custom.gpu"],
        executors: [
          { kind: "claude", models: [] },
          { kind: "codex", models: [] },
        ],
      },
    });
    const queuedTask = makeSnapshot("task_claimable_1", {
      title: "Run GPU benchmark",
      status: "queued",
    });

    render(
      <WorkersView
        workers={[richWorker, pendingWorker]}
        tasks={[queuedTask, makeSnapshot("running-3", {
          title: "Render build", status: "running", slotId: "slot-3", claimedWorkerId: richWorker.workerId,
        }), makeSnapshot("idle-1", {
          title: "Collect inputs", status: "idle", slotId: "slot-1", claimedWorkerId: richWorker.workerId,
        })]}
        canManage
        onApproveWorker={async () => undefined}
        onRotateWorker={async () => ({ workerId: "w", credential: "c" })}
        onRevokeWorker={async () => undefined}
        onUpdateWorker={async (workerId, request) => ({
          workerId,
          permissionTier: request.permissionTier ?? "worker",
          name: request.name ?? null,
          draining: request.draining ?? false,
        })}
        onFetchWorkerDetail={async (workerId) => ({
          ...workerDetail(workerId === richWorker.workerId ? richWorker : pendingWorker),
          rotatedAtMs: Date.now() - 60_000,
          claimableTaskIds: workerId === richWorker.workerId ? [queuedTask.id] : [],
        })}
        onSelectTask={onSelectTask}
        onOpenPairing={() => undefined}
        onCopyText={() => undefined}
      />,
    );

    // Overview row surfaces multi-harness icons and unknown capability warning.
    const row = screen.getByRole("option", { name: /Build Host/ });
    expect(row.textContent).toContain("Claude");
    expect(row.textContent).toContain("Codex");
    expect(row.textContent).toContain("1 unknown");

    // Click row to open Drawer and inspect Claimable Queue, Segmented Capacity, and rotatedAtMs.
    fireEvent.click(row);
    const claimableBtn = await screen.findByRole("button", { name: "Run GPU benchmark" });
    fireEvent.click(claimableBtn);
    expect(onSelectTask).toHaveBeenCalledWith("task_claimable_1", ["task_claimable_1"]);
    expect(screen.getByText(/Credential rotated/)).toBeTruthy();
    const segments = document.querySelectorAll(".worker-detail .fleet-slot-actions > *");
    expect(segments).toHaveLength(4);
    expect(segments[2].getAttribute("aria-label")).toContain("Render build");
    fireEvent.click(segments[2]);
    expect(onSelectTask).toHaveBeenCalledWith("running-3", ["idle-1", "running-3"]);
    const occupied = screen.getByRole("region", { name: "Occupied slots" });
    expect(Array.from(occupied.querySelectorAll(".worker-slot-label"), el => el.textContent)).toEqual(["Slot 1", "Slot 3"]);

    // Click Pending chip to filter.
    fireEvent.click(screen.getByRole("button", { name: "Pending 1" }));
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("option", { name: /Pending Box/ })).toBeTruthy();
    expect(screen.queryByRole("option", { name: /Build Host/ })).toBeNull();
  });
});

describe("WorkersView live detail refresh", () => {
  it("rereads the open Worker detail on refresh and Worker revisions without hiding the last read", async () => {
    const queued = makeSnapshot("task_claimable_live", { title: "Claim me", status: "queued" });
    let finish!: () => void;
    const fetchDetail = vi
      .fn()
      .mockResolvedValueOnce({ ...workerDetail(ALPHA), claimableTaskIds: [] })
      .mockImplementationOnce(
        () =>
          new Promise((done) => {
            finish = () => done({ ...workerDetail(ALPHA), claimableTaskIds: [queued.id] });
          }),
      )
      .mockResolvedValue({ ...workerDetail(ALPHA), claimableTaskIds: [queued.id] });
    const view = (refreshRevision: number, workerRevision: number) => (
      <WorkersView
        workers={[ALPHA]}
        tasks={[queued]}
        canManage
        refreshRevision={refreshRevision}
        workerRevision={workerRevision}
        onApproveWorker={async () => undefined}
        onRotateWorker={async () => ({ workerId: ALPHA.workerId, credential: ROTATED })}
        onRevokeWorker={async () => undefined}
        onUpdateWorker={async (workerId) => ({
          workerId,
          permissionTier: "worker",
          name: null,
          draining: false,
        })}
        onFetchWorkerDetail={fetchDetail}
        onSelectTask={() => undefined}
        onOpenPairing={() => undefined}
        onCopyText={() => undefined}
      />
    );
    const { rerender } = render(view(0, 0));
    await waitFor(() => expect(screen.queryByText("Loading…")).toBeNull());
    expect(fetchDetail).toHaveBeenCalledTimes(1);
    expect(screen.queryByLabelText("Claimable queue")).toBeNull();

    // A Worker change hint rereads the detail in the background.
    rerender(view(0, 1));
    expect(fetchDetail).toHaveBeenCalledTimes(2);
    expect(screen.queryByText("Loading…")).toBeNull();
    // A burst while that read is in flight runs exactly one more read afterwards.
    rerender(view(1, 1));
    rerender(view(2, 2));
    expect(fetchDetail).toHaveBeenCalledTimes(2);
    await act(async () => {
      finish();
      await Promise.resolve();
    });
    await waitFor(() => expect(fetchDetail).toHaveBeenCalledTimes(3));
    expect(await screen.findByLabelText("Claimable queue")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Claim me" })).toBeTruthy();
  });
});
