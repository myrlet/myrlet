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

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { WorkerRecord } from "../api/types";
import { makeSnapshot, makeWorker, workerDetail } from "../test/fixtures";
import { WorkersView } from "./WorkersView";

afterEach(cleanup);

const ALPHA = makeWorker("wkr_alpha0000001", { name: "Alpha" });
const BRAVO = makeWorker("wkr_bravo0000001", { name: "Bravo" });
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
        return { hubId: "hub-test", workerId, credential: ROTATED };
      }}
      onRevokeWorker={async () => undefined}
      onUpdateWorker={async (workerId, request) => ({
        workerId,
        permissionTier: request.permissionTier ?? "worker",
        name: request.name ?? null,
        roles: request.roles ?? [],
      })}
      onFetchWorkerDetail={async (workerId) =>
        workerDetail(workers.find((worker) => worker.workerId === workerId) ?? makeWorker(workerId))
      }
      onSelectTask={() => undefined}
      onOpenPairing={() => undefined}
      onCopyText={() => undefined}
      onClose={() => undefined}
    />
  );
}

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
      within(screen.getByRole("group", { name: "Filter Workers by status" })).getByRole(
        "button",
        { name: /Online/ },
      ),
    );

    fireEvent.click(screen.getByLabelText("More actions"));
    fireEvent.click(screen.getByText("Rotate credential"));
    fireEvent.click(screen.getByText("Confirm rotate"));

    expect(await screen.findByText("New credential (shown once)")).toBeTruthy();
    expect(screen.getByText(ROTATED)).toBeTruthy();
    // Bravo left the Online filter, but its detail canvas stayed mounted.
    const detail = container.querySelector(".worker-detail");
    expect(detail?.getAttribute("aria-label")).toBe("Bravo details");

    fireEvent.click(
      within(screen.getByRole("group", { name: "Filter Workers by status" })).getByRole(
        "button",
        { name: /^All/ },
      ),
    );
    fireEvent.click(screen.getByRole("option", { name: /Alpha/ }));
    fireEvent.click(screen.getByRole("option", { name: /Bravo/ }));

    expect(screen.queryByText("New credential (shown once)")).toBeNull();
  });

  it("keeps the drawer when the only Worker leaves the visible filter", async () => {
    render(<Harness initial={[ALPHA]} />);
    await act(async () => {
      await Promise.resolve();
    });

    fireEvent.click(screen.getByRole("option", { name: /Alpha/ }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Filter Workers by status" })).getByRole(
        "button",
        { name: /Online/ },
      ),
    );
    fireEvent.click(screen.getByLabelText("More actions"));
    fireEvent.click(screen.getByText("Rotate credential"));
    fireEvent.click(screen.getByText("Confirm rotate"));

    expect(await screen.findByText("New credential (shown once)")).toBeTruthy();
    expect(screen.getByText(ROTATED)).toBeTruthy();
  });

  it("counts a pending Worker only under Pending, never as offline", async () => {
    const pendingWorker = makeWorker("wkr_pending00001", {
      name: "Pending Box",
      approval: "pending",
      online: true,
    });
    render(<Harness initial={[ALPHA, pendingWorker]} />);
    await act(async () => {
      await Promise.resolve();
    });

    expect(screen.getByRole("button", { name: "1 Pending" })).toBeTruthy();
    // ALPHA is online; the connected-but-unapproved Worker is not offline too.
    expect(screen.queryByText(/offline ·/)).toBeNull();
    expect(
      within(screen.getByRole("group", { name: "Filter Workers by status" }))
        .getByRole("button", { name: /Offline/ })
        .hasAttribute("disabled"),
    ).toBe(true);
  });

  it("closes an unrelated drawer when a manual status filter excludes it", async () => {
    const pendingWorker = makeWorker("wkr_pending00001", {
      name: "Pending Box",
      approval: "pending",
      online: true,
    });
    render(<Harness initial={[ALPHA, pendingWorker]} />);
    await act(async () => {
      await Promise.resolve();
    });

    fireEvent.click(screen.getByRole("option", { name: /Alpha/ }));
    expect(
      document.querySelector(".workers-detail-drawer")?.getAttribute("aria-label"),
    ).toBe("Alpha detail drawer");

    fireEvent.click(
      within(screen.getByRole("group", { name: "Filter Workers by status" })).getByRole(
        "button",
        { name: /Pending/ },
      ),
    );

    expect(document.querySelector(".workers-detail-drawer")).toBeNull();
    expect(screen.getByRole("option", { name: /Pending Box/ })).toBeTruthy();
  });

  it("supports Overview-first rows, clickable Pending chip, Claimable Queue, and rotatedAtMs in Drawer", async () => {
    const onSelectTask = vi.fn();
    const pendingWorker = makeWorker("wkr_pending00001", {
      name: "Pending Box",
      approval: "pending",
      online: true,
    });
    const richWorker = makeWorker("wkr_rich00000001", {
      name: "Build Host",
      roles: ["gpu", "frontend"],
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
        tasks={[queuedTask]}
        canManage
        onApproveWorker={async () => undefined}
        onRotateWorker={async () => ({ hubId: "h", workerId: "w", credential: "c" })}
        onRevokeWorker={async () => undefined}
        onUpdateWorker={async (workerId, request) => ({
          workerId,
          permissionTier: request.permissionTier ?? "worker",
          name: request.name ?? null,
          roles: request.roles ?? [],
        })}
        onFetchWorkerDetail={async (workerId) => ({
          ...workerDetail(workerId === richWorker.workerId ? richWorker : pendingWorker),
          rotatedAtMs: Date.now() - 60_000,
          claimableTaskIds: workerId === richWorker.workerId ? [queuedTask.id] : [],
        })}
        onSelectTask={onSelectTask}
        onOpenPairing={() => undefined}
        onCopyText={() => undefined}
        onClose={() => undefined}
      />,
    );

    // Overview row surfaces multi-harness icons and unknown capability warning.
    const row = screen.getByRole("option", { name: /Build Host/ });
    expect(row.querySelector('.worker-row-harnesses [data-kind="claude"]')).not.toBeNull();
    expect(row.querySelector('.worker-row-harnesses [data-kind="codex"]')).not.toBeNull();
    expect(row.textContent).toContain("1 unknown");

    // Click row to open Drawer and inspect Claimable Queue, Segmented Capacity, and rotatedAtMs.
    fireEvent.click(row);
    const claimableBtn = await screen.findByRole("button", { name: "Run GPU benchmark" });
    fireEvent.click(claimableBtn);
    expect(onSelectTask).toHaveBeenCalledWith("task_claimable_1");
    expect(screen.getByText(/Credential rotated/)).toBeTruthy();
    expect(document.querySelectorAll(".workers-detail-drawer .worker-capacity-segment")).toHaveLength(4);

    // Click Pending chip to filter.
    fireEvent.click(screen.getByRole("button", { name: "1 Pending" }));
    expect(screen.getByRole("option", { name: /Pending Box/ })).toBeTruthy();
    expect(screen.queryByRole("option", { name: /Build Host/ })).toBeNull();
  });
});
