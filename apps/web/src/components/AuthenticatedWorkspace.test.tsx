/**
 * Workspace navigation defaults and the narrowings that remain.
 *
 * A first visit opens on Canvas with All Tasks; Canvas and All lead their
 * toggles. The global search/jump field and Command Palette are gone, so their
 * hotkey and shortcut entry must not reappear. A jump from a Worker Slot still
 * widens an active narrowing before the hidden-selection rule can retract it.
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
const ENDED = makeSnapshot("task-ended", { status: "finished", title: "Ended visible" });

type WorkspaceHub = ComponentProps<typeof AuthenticatedWorkspace>["hub"];

function Harness({
  calls,
  tasks = [TARGET, OTHER, ENDED],
  settings = { requireWorkerApproval: false },
  settingsError = null,
}: {
  readonly calls: (string | null)[];
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly settings?: { requireWorkerApproval: boolean } | null;
  readonly settingsError?: string | null;
}) {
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
    session: { baseUrl: "" },
    eventCursor: 0,
    snapshot: null,
    tasks,
    workers: [WORKER] as readonly WorkerRecord[],
    workspaces: [{ id: "general", name: "General", createdAtMs: 1, updatedAtMs: 1 }],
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
    settings,
    settingsError,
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

describe("AuthenticatedWorkspace navigation defaults", () => {
  it("opens on Canvas with All Tasks, Canvas and All leading their toggles", () => {
    render(<Harness calls={[]} />);

    const viewSwitch = screen.getByRole("group", { name: "Task view" });
    const viewButtons = within(viewSwitch).getAllByRole("button");
    expect(viewButtons.map((button) => button.textContent)).toEqual(["Canvas", "List"]);
    expect(viewButtons[0]?.getAttribute("aria-pressed")).toBe("true");
    expect(viewButtons[1]?.getAttribute("aria-pressed")).toBe("false");

    const perspectiveSwitch = screen.getByRole("group", { name: "Task perspective" });
    const perspectiveButtons = within(perspectiveSwitch).getAllByRole("button");
    expect(perspectiveButtons[0]?.textContent).toBe("All");
    expect(perspectiveButtons[1]?.textContent).toContain("Active");
    expect(perspectiveButtons[0]?.getAttribute("aria-pressed")).toBe("true");
    expect(perspectiveButtons[1]?.getAttribute("aria-pressed")).toBe("false");

    expect(document.querySelector(".view-body")?.getAttribute("data-view")).toBe("board");
  });

  it("explains an empty Active scope and returns directly to the finished Tasks in All", async () => {
    render(<Harness calls={[]} tasks={[ENDED]} />);

    const perspective = screen.getByRole("group", { name: "Task perspective" });
    fireEvent.click(within(perspective).getByRole("button", { name: /Active/ }));
    expect(within(perspective).getByRole("button", { name: /Active/ }).getAttribute("aria-pressed")).toBe("true");

    /* All three assertions run: no early `return waitFor(...)`, whose trailing
       `expect`s would settle after the test already resolved. */
    await waitFor(() => {
      expect(screen.getByText("没有任务符合当前筛选")).toBeTruthy();
      expect(screen.queryByText("此工作区没有任务")).toBeNull();
    });

    fireEvent.click(screen.getByRole("button", { name: "查看全部任务" }));

    expect(
      within(perspective).getByRole("button", { name: "All" }).getAttribute("aria-pressed"),
    ).toBe("true");
    expect(document.querySelectorAll(".atlas-node").length).toBeGreaterThan(0);
  });

  it("has no global search or palette entry and ignores the palette hotkey", () => {
    render(<Harness calls={[]} />);

    expect(screen.queryByLabelText("Search tasks")).toBeNull();
    expect(screen.queryByPlaceholderText(/search or jump/i)).toBeNull();

    fireEvent.keyDown(document, { key: "k", ctrlKey: true });
    fireEvent.keyDown(document, { key: "k", metaKey: true });
    expect(screen.queryByRole("dialog", { name: /command palette/i })).toBeNull();
    expect(screen.queryByText(/command palette/i)).toBeNull();

    fireEvent.keyDown(document, { key: "?" });
    const sheet = screen.getByRole("dialog", { name: "Keyboard shortcuts" });
    expect(within(sheet).queryByText(/command palette/i)).toBeNull();
    expect(within(sheet).queryByText("⌘K")).toBeNull();
    expect(within(sheet).getByText("Fit the Board to the current workspace")).toBeTruthy();

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Keyboard shortcuts" })).toBeNull();
  });
});

describe("AuthenticatedWorkspace jumpToTask", () => {
  it("clears the status narrowing before opening a Task from a Worker Slot", async () => {
    const calls: (string | null)[] = [];
    render(<Harness calls={calls} />);

    fireEvent.click(screen.getByRole("button", { name: "Status" }));
    const statusMenu = screen.getByRole("menu", { name: "Filter by status" });
    const queuedOption = within(statusMenu).getByRole("menuitemcheckbox", {
      name: /待认领/,
    });
    // The filter menu teaches the mapping: shared 16px icon plus visible label.
    expect(queuedOption.querySelector('svg.status-icon[data-status="queued"]')).not.toBeNull();
    expect(within(queuedOption).getByText("待认领")).toBeTruthy();
    fireEvent.click(queuedOption);
    expect(screen.getByRole("button", { name: "待认领" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Workers" }));
    const panel = document.querySelector(".workers-panel");
    expect(panel).not.toBeNull();
    fireEvent.click(await within(panel as HTMLElement).findByText("Filtered target"));

    await waitFor(() => expect(calls).toContain(TARGET.id));
    expect(screen.getByRole("button", { name: "Status" })).toBeTruthy();

    // The hidden-selection effect must not retract what the jump just opened.
    expect(calls.slice(calls.indexOf(TARGET.id) + 1)).not.toContain(null);
  });
});

describe("AuthenticatedWorkspace Worker administration", () => {
  it("keeps Worker management available when the Security & Trust read failed", async () => {
    render(<Harness calls={[]} settings={null} settingsError="settings are unavailable" />);

    fireEvent.click(screen.getByRole("button", { name: "Workers" }));
    const panel = document.querySelector(".workers-panel") as HTMLElement;
    expect(panel).not.toBeNull();

    // The optional policy read is a separate fact; it must not turn the
    // Workers surface read-only.
    expect(await within(panel).findByRole("button", { name: /Pair worker/i })).toBeTruthy();
    // The policy error stays scoped to the Security & Trust control.
    expect(panel.textContent).not.toContain("settings are unavailable");
  });
});
