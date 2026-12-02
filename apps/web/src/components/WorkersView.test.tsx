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
import { afterEach, describe, expect, it } from "vitest";

import type { WorkerRecord } from "../api/types";
import { makeWorker, workerDetail } from "../test/fixtures";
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

  it("keeps the canvas when the only Worker leaves the visible filter", async () => {
    render(<Harness initial={[ALPHA]} />);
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
  });
});
