/**
 * UI-02: a Task opened from the Workers drawer must not be cancelled by the
 * workspace's own "hidden selection" rule.
 *
 * The jump widens the current filter first (status, query, perspective), so a
 * Task revealed from outside the List is visible by the time its detail opens.
 */

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useCallback, useState } from "react";
import type { ComponentProps } from "react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { makeSnapshot, makeWorker, workerDetail } from "../test/fixtures";
import { AuthenticatedWorkspace } from "./AuthenticatedWorkspace";

afterEach(cleanup);

const WORKER = makeWorker("wkr_worker0000001", { name: "Builder", activeTasks: 1 });

const TARGET = makeSnapshot("task-target", {
  status: "dispatched",
  title: "Filtered target",
  claimedWorkerId: WORKER.workerId,
  slotId: "slot-1",
});
const OTHER = makeSnapshot("task-other", { status: "queued", title: "Other visible" });

type WorkspaceHub = ComponentProps<typeof AuthenticatedWorkspace>["hub"];

function Harness({ calls }: { readonly calls: (string | null)[] }) {
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const selectTask = useCallback(
    async (taskId: string | null) => {
      calls.push(taskId);
      setSelectedTaskId(taskId);
    },
    [calls],
  );

  const hub = {
    connection: "connected",
    eventCursor: 0,
    snapshot: null,
    tasks: [TARGET, OTHER] as readonly SnapshotTaskSummary[],
    workers: [WORKER] as readonly WorkerRecord[],
    selectedTaskId,
    selectedTask: null,
    selectedTree: null,
    detailLoading: false,
    detailError: null,
    selectTask,
    retrySelected: async () => undefined,
    clearDetailError: () => undefined,
    refresh: async () => undefined,
    disconnect: () => undefined,
    enrollmentCode: null,
    issuingCode: false,
    createEnrollmentCode: async () => undefined,
    rotateWorker: async () => ({ hubId: "hub-test", workerId: WORKER.workerId, credential: "" }),
    revokeWorker: async () => undefined,
    approveWorker: async () => undefined,
    updateWorker: async (workerId: string) => ({
      workerId,
      permissionTier: "worker" as const,
      name: null,
      roles: [],
    }),
    fetchWorkerDetail: async (workerId: string) => workerDetail(makeWorker(workerId)),
    capabilities: [],
    settings: { requireWorkerApproval: false },
    updateSecurityTrust: async () => undefined,
    clientRef: { current: null },
    activityHint: null,
  } as unknown as WorkspaceHub;

  return (
    <AuthenticatedWorkspace
      hub={hub}
      baseUrl=""
      theme="system"
      onChangeTheme={() => undefined}
      notify={() => undefined}
    />
  );
}

describe("AuthenticatedWorkspace jumpToTask", () => {
  it("clears the active search before opening a Task from a Worker Slot", async () => {
    const calls: (string | null)[] = [];
    render(<Harness calls={calls} />);

    const search = screen.getByLabelText("Search tasks");
    fireEvent.change(search, { target: { value: "other" } });
    expect((search as HTMLInputElement).value).toBe("other");

    fireEvent.click(screen.getByRole("button", { name: "Workers" }));
    const panel = document.querySelector(".workers-panel");
    expect(panel).not.toBeNull();
    fireEvent.click(await within(panel as HTMLElement).findByText("Filtered target"));

    await waitFor(() => expect((search as HTMLInputElement).value).toBe(""));
    await waitFor(() => expect(calls).toContain(TARGET.id));

    // The hidden-selection effect must not retract what the jump just opened.
    expect(calls.slice(calls.indexOf(TARGET.id) + 1)).not.toContain(null);
  });
});
