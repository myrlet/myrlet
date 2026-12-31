/**
 * Workspace navigation defaults and the narrowings that remain.
 *
 * A first visit opens on Canvas with All Tasks; Canvas and All lead their
 * toggles. The global search/jump field and Command Palette are gone, so their
 * hotkey and shortcut entry must not reappear. A jump from a Worker Slot still
 * widens an active narrowing before the hidden-selection rule can retract it.
 */

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useCallback, useState } from "react";
import type { ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../api/client";
import type { SnapshotTaskSummary, WorkerRecord } from "../api/types";
import type { HubNotificationAlert } from "../model/hubNotifications";
import { makeSnapshot, makeTaskRecord, makeWorker, workerDetail } from "../test/fixtures";
import { useWorkspaceStore } from "../state/useWorkspaceStore";
import { AuthenticatedWorkspace } from "./AuthenticatedWorkspace";

afterEach(() => {
  cleanup();
  useWorkspaceStore.getState().resetWorkspaceUi();
  window.history.replaceState(null, "", "/");
  window.localStorage.clear();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const WORKER = makeWorker("4TBQYXS9A7PW3C77", { name: "Builder", activeTasks: 1 });

const TARGET = makeSnapshot("task-target", {
  status: "running",
  title: "Filtered target",
  claimedWorkerId: WORKER.workerId,
  slotId: "slot-1",
});
const OTHER = makeSnapshot("task-other", { status: "queued", title: "Other visible" });
const ENDED = makeSnapshot("task-ended", { status: "finished", title: "Ended visible" });

type WorkspaceHub = ComponentProps<typeof AuthenticatedWorkspace>["hub"];

function Harness({
  calls,
  client = null,
  refreshSnapshot,
  lastSyncedAtMs,
  tasks = [TARGET, OTHER, ENDED],
  workers = [WORKER],
  settings = { requireWorkerApproval: false },
  settingsError = null,
  adminAuthorization = "confirmed",
  logoutError = null,
  logoutPending = false,
  logout = () => undefined,
  notificationAlerts = [],
  notify = () => undefined,
  announcedNotifications,
}: {
  readonly calls: (string | null)[];
  readonly client?: HubClient | null;
  readonly refreshSnapshot?: () => Promise<void>;
  readonly lastSyncedAtMs?: number;
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly workers?: readonly WorkerRecord[];
  readonly settings?: { requireWorkerApproval: boolean } | null;
  readonly settingsError?: string | null;
  readonly adminAuthorization?: "unknown" | "confirmed" | "denied";
  readonly logoutError?: string | null;
  readonly logoutPending?: boolean;
  readonly logout?: () => void;
  readonly notificationAlerts?: readonly HubNotificationAlert[];
  readonly notify?: (message: string, tone?: "neutral" | "error", action?: { readonly label: string; readonly onAction: () => void }) => void;
  readonly announcedNotifications?: Set<string>;
}) {
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const selectTask = useCallback(
    async (taskId: string | null) => {
      calls.push(taskId);
      setSelectedTaskId(taskId);
    },
    [calls],
  );

  const selection = tasks.find((task) => task.id === selectedTaskId);
  const hub = {
    connection: "connected",
    session: { baseUrl: "" },
    refreshRevision: 0,
    workerRevision: 0,
    archiveRevision: 0,
    accessRevision: 0,
    snapshot: { tasks, workers, totalTasks: tasks.length, tasksTruncated: false, generatedAtMs: 1 },
    tasks,
    workers,
    spaces: [{ id: "general", name: "General", createdAtMs: 1, updatedAtMs: 1 }],
    selectedTask: selectedTaskId ? makeTaskRecord(selectedTaskId, selection && {
      status: selection.status,
      archivedAtMs: selection.archivedAtMs,
    }) : null,
    selectedTree: null,
    detailLoading: false,
    detailError: null,
    selectTask,
    retrySelected: async () => undefined,
    clearDetailError: () => undefined,
    refresh: async () => undefined,
    refreshSnapshot,
    lastSyncedAtMs,
    disconnect: () => undefined,
    logout,
    logoutError,
    logoutPending,
    clearLogoutError: () => undefined,
    enrollmentCode: null,
    issuingCode: false,
    createEnrollmentCode: async () => undefined,
    rotateWorker: async () => ({ workerId: WORKER.workerId, credential: "" }),
    revokeWorker: async () => undefined,
    approveWorker: async () => undefined,
    updateWorker: async (workerId: string) => ({
      workerId,
      permissionTier: "worker" as const,
      name: null,
    }),
    fetchWorkerDetail: async (workerId: string) => workerDetail(makeWorker(workerId)),
    capabilities: [],
    settings,
    settingsError,
    adminAuthorization,
    updateSecurityTrust: async () => undefined,
    clientRef: { current: client },
    notificationAlerts,
    activityHint: null,
  } as unknown as WorkspaceHub;

  return (
    <AuthenticatedWorkspace
      hub={hub}
      baseUrl=""
      theme="system"
      onChangeTheme={() => undefined}
      notify={notify}
      announcedNotifications={announcedNotifications}
    />
  );
}

describe("AuthenticatedWorkspace navigation defaults", () => {
  function openFilters(): HTMLElement {
    fireEvent.click(screen.getByRole("button", { name: /^Filter Tasks$|^Filter, / }));
    return screen.getByRole("dialog", { name: "Filters" });
  }

  function perspectiveGroup(): HTMLElement {
    return screen.getByRole("group", { name: "Focus perspective" });
  }

  it("only refreshes quiet, visible Worker views and defers after a newer snapshot", async () => {
    vi.useFakeTimers();
    const refreshSnapshot = vi.fn(async () => undefined);
    const view = () => <Harness calls={[]} refreshSnapshot={refreshSnapshot} lastSyncedAtMs={Date.now()} />;
    const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
    try {
      const { rerender } = render(view());
      await advance(12_000);
      expect(refreshSnapshot).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("tab", { name: "List" }));
      act(() => {
        useWorkspaceStore.getState().setListGroup("worker");
        useWorkspaceStore.getState().setSlotsOpen(true);
      });
      await advance(1);
      expect(refreshSnapshot).toHaveBeenCalledTimes(1);
      rerender(view());
      await advance(6000);
      rerender(view());
      await advance(9999);
      expect(refreshSnapshot).toHaveBeenCalledTimes(1);
      await advance(1);
      expect(refreshSnapshot).toHaveBeenCalledTimes(2);
      rerender(view());
      fireEvent.click(screen.getByRole("tab", { name: "Topology" }));
      await advance(10_000);
      expect(refreshSnapshot).toHaveBeenCalledTimes(2);
    } finally {
      cleanup();
      vi.useRealTimers();
    }
  });

  it("keeps the measured grid after switching back from List", async () => {
    vi.useFakeTimers();
    // jsdom has no layout. Give the real stage desktop dimensions so the
    // topology camera has something to frame.
    vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(1440);
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(800);
    try {
      render(<Harness calls={[]} tasks={[TARGET, OTHER]} />);
      const positions = () => Array.from(document.querySelectorAll<HTMLElement>(".atlas-node"),
        card => card.style.transform);
      const before = positions();
      expect(new Set(before.map(transform => transform.split(",")[0])).size).toBe(2);
      fireEvent.click(screen.getByRole("tab", { name: "List" }));
      await act(() => vi.advanceTimersByTimeAsync(600));
      fireEvent.click(screen.getByRole("tab", { name: "Topology" }));
      await act(() => vi.advanceTimersByTimeAsync(600));
      expect(positions()).toEqual(before);
    } finally {
      cleanup();
      vi.restoreAllMocks();
      vi.useRealTimers();
    }
  });

  it("never overlaps two slot cards on the first paint of a repeated view flip", async () => {
    const dispatched = ["slot-3", "slot-1", "slot-4", "slot-2"].map((slotId, index) =>
      makeSnapshot(`task-slot-${index}`, {
        status: "running",
        title: `Slot card ${index}`,
        claimedWorkerId: WORKER.workerId,
        slotId,
      }),
    );
    vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(1440);
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(800);
    try {
      render(<Harness calls={[]} tasks={dispatched} />);
      for (let flip = 0; flip < 3; flip += 1) {
        fireEvent.click(screen.getByRole("tab", { name: "List" }));
        if (flip === 0) await openSlots();
        await screen.findByRole("region", { name: "Slot timeline" });
        const cards = Array.from(
          document.querySelectorAll<HTMLElement>(".worker-slots-view [data-task-id]"),
        );
        expect(cards.length).toBe(dispatched.length);
        // First paint: no transient projection transform may be in flight.
        for (const card of cards) {
          expect(card.style.transform).toBe("");
          expect(card.getAnimations?.() ?? []).toHaveLength(0);
        }
        // One card per Task: nothing is duplicated into an overlap.
        const ids = new Set(cards.map((card) => card.dataset.taskId));
        expect(ids.size).toBe(cards.length);
        // Numeric Slot order, independent of the Snapshot's arbitrary order.
        expect(cards.map((card) => card.textContent?.match(/Slot (\d+)/)?.[1])).toEqual([
          "1",
          "2",
          "3",
          "4",
        ]);
        fireEvent.click(screen.getByRole("tab", { name: "Topology" }));
      }
    } finally {
      cleanup();
      vi.restoreAllMocks();
    }
  });

  it("returns from History to the same projection using the dock", () => {
    render(<Harness calls={[]} tasks={[TARGET, ENDED]} />);
    const toggle = screen.getByRole("button", {name: /^History/});
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(screen.getByRole("tab", {name: "Topology"}));
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
  });

  it("keeps History, its query, and the reading row behind Task detail", async () => {
    render(<Harness calls={[]} tasks={[TARGET, OTHER, ENDED]} />);
    const ledger = within(screen.getByRole("region", { name: "History ledger" }));
    fireEvent.click(ledger.getByRole("button", { name: /^History/ }));
    fireEvent.click(ledger.getByRole("button", { name: "Search history" }));
    const search = ledger.getByRole("searchbox", { name: "Search history" });
    fireEvent.change(search, { target: { value: "Ended" } });
    const row = ledger.getByText("Ended visible").closest<HTMLButtonElement>(".history-ledger-row")!;
    fireEvent.click(row);
    // The first archived Task loads the workbench chunk on demand.
    expect(await screen.findByRole("dialog", { name: "Task workbench" }, { timeout: 5000 })).toBeTruthy();
    expect(ledger.getByRole("button", { name: /^History/, hidden: true }).getAttribute("aria-expanded")).toBe("true");
    expect((ledger.getByRole("searchbox", { name: "Search history", hidden: true }) as HTMLInputElement).value).toBe("Ended");
    expect(row.dataset.reading).toBe("true");

    fireEvent.keyDown(screen.getByRole("dialog", { name: "Task workbench" }), { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(row));
    expect(row.dataset.returned).toBe("true");
    expect(ledger.getByRole("button", { name: /^History/, hidden: true }).getAttribute("aria-expanded")).toBe("true");
    expect((ledger.getByRole("searchbox", { name: "Search history", hidden: true }) as HTMLInputElement).value).toBe("Ended");
  });

  it("keeps the canvas in its normal state when History opens an archived Task", async () => {
    render(<Harness calls={[]} tasks={[TARGET, OTHER, { ...ENDED, archivedAtMs: 10 }]} />);
    fireEvent.click(screen.getByRole("button", { name: /History/i }));
    const archived = screen.getByRole("button", { name: "Include archived (1)" });
    expect(archived.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(archived);
    expect(screen.queryByText("Ended visible")).toBeNull();
    fireEvent.click(archived);
    expect(screen.getByText("Archived")).toBeTruthy();
    fireEvent.click(screen.getByText("Ended visible"));
    expect(await screen.findByRole("button", { name: "Back to History" }, { timeout: 5000 })).toBeTruthy();
    expect(within(screen.getByRole("dialog")).getByText("Archived")).toBeTruthy();
    expect(document.querySelector('.atlas-node[data-dimmed="true"], .atlas-node[data-selected="true"]')).toBeNull();
  });

  it("reveals both archived records when switching to an archive-only space and respects manual hiding", async () => {
    const archived = { ...ENDED, archivedAtMs: 100, spaceId: "myrlet" };
    render(<Harness calls={[]} tasks={[TARGET, archived, { ...archived, id: "second", title: "Second result" }]} />);
    fireEvent.click(screen.getByRole("button", { name: /Choose Space/ }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: /myrlet, 2 tasks/ }));
    const ledger = within(screen.getByRole("region", { name: "History ledger" }));
    expect(ledger.getByText("Ended visible")).toBeTruthy();
    expect(ledger.getByText("Second result")).toBeTruthy();
    fireEvent.click(ledger.getByText("Include archived (2)"));
    expect(ledger.queryByText("Second result")).toBeNull();
    fireEvent.click(ledger.getByText("Include archived (2)"));
    fireEvent.click(ledger.getByText("Second result"));
    expect(await screen.findByRole("button", { name: "Back to History" }, { timeout: 5000 })).toBeTruthy();
  });

  it("does not expand Staging behind the task dialog when stepping from a slot", async () => {
    const calls: (string | null)[] = [];
    render(<Harness calls={calls} />);
    fireEvent.click(screen.getByRole("tab", { name: "List" }));
    await openSlots();
    const staging = await screen.findByRole("button", { name: /Staging/ });
    fireEvent.click(screen.getByRole("button", { name: /Slot 1 Filtered target/ }));
    const dialog = await screen.findByRole("dialog", { name: "Task workbench" });
    fireEvent.keyDown(dialog, { key: "k" });
    expect(calls).toEqual([TARGET.id, OTHER.id]);
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(staging.getAttribute("aria-expanded")).toBe("false");
  });

  it("keeps terminal tasks accessible from List and only offers Locate for canvas rows", async () => {
    render(<Harness calls={[]} tasks={[{ ...ENDED, archivedAtMs: 1 }]} />);
    fireEvent.click(screen.getByRole("tab", { name: "List" }));
    expect(screen.getByRole("button", { name: /^History/ }).getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("Ended visible")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Search tasks" }));
    const list = within(await screen.findByRole("dialog", { name: "Task list" }));
    expect(list.getByText("Include archived (1)").getAttribute("aria-pressed")).toBe("true");
    expect(list.getByText("Archived")).toBeTruthy();
    expect(list.queryByText("Locate on canvas")).toBeNull();
    fireEvent.keyDown(list.getByRole("combobox"), { key: "Enter", shiftKey: true });
    expect(list.getByRole("treeitem")).toBeTruthy();
  });

  it("counts only topology-eligible finished tasks and preserves edges when filtering", () => {
    const connected = { ...ENDED, id: "linked", title: "Linked item", dependencies: [{ taskId: TARGET.id, condition: "finished" as const }] };
    render(<Harness calls={[]} tasks={[TARGET, ENDED, connected]} />);
    openFilters();
    const option = within(screen.getByRole("group", { name: "Filter by status" })).getByRole("button", { name: /Finished/ });
    expect(within(option).getByText("1")).toBeTruthy();
    fireEvent.click(option);
    expect(screen.queryByText("No loaded Tasks match the current filters")).toBeNull();
    expect(screen.getByText("Linked item")).toBeTruthy();
  });

  it("opens on Canvas with List panel closed and All selected in the Filter popover", () => {
    render(<Harness calls={[]} />);

    const listGroup = screen.getByRole("group", { name: "Task list panel" });
    const listBtn = within(listGroup).getByRole("button", { name: "Search tasks" });
    expect(listBtn.getAttribute("aria-pressed")).toBe("false");

    openFilters();
    const perspectiveButtons = within(perspectiveGroup()).getAllByRole("button");
    expect(perspectiveButtons[0]?.textContent).toBe("All");
    expect(perspectiveButtons[1]?.textContent).toContain("Active");
    expect(perspectiveButtons[0]?.getAttribute("aria-pressed")).toBe("true");
    expect(perspectiveButtons[1]?.getAttribute("aria-pressed")).toBe("false");

    expect(document.querySelector(".view-body")?.getAttribute("data-view")).toBe("board");
  });

  it("drops a previous Space's location and isolation without dismissing Inbox", async () => {
    render(<Harness calls={[]} tasks={[TARGET, { ...OTHER, spaceId: "release" }]} />);
    act(() => {
      const store = useWorkspaceStore.getState();
      store.locateTask(TARGET.id);
      store.setIsolated(true);
      store.openInbox();
    });
    fireEvent.click(screen.getByRole("button", { name: /Choose Space/ }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: /release, 1 task/ }));
    expect(useWorkspaceStore.getState()).toMatchObject({ locatedTaskId: null, isolated: false, surface: { kind: "inbox" } });
  });

  it("scopes execution statistics to the chosen Space and keeps capacity global", async () => {
    render(<Harness calls={[]} tasks={[TARGET, { ...ENDED, spaceId: "release" }]} />);
    const statistics = async () => {
      fireEvent.click(screen.getByRole("button", { name: /Workspace statistics · 1\/2 slots/ }));
      return within(await screen.findByRole("dialog", { name: "Workspace statistics" }));
    };
    const all = await statistics();
    expect(all.getByRole("heading", { name: "All Tasks" })).toBeTruthy();
    expect(all.getByText("Finished").textContent).toContain("1/2");
    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: /Choose Space/ }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: /release, 1 task/ }));
    const scoped = await statistics();
    expect(scoped.getByRole("heading", { name: "release" })).toBeTruthy();
    expect(scoped.getByText("Finished").textContent).toContain("1/1");
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Workspace statistics" })).toBeNull());
  });

  it("shares status selections and counts in Filter and clears them with Escape", () => {
    const tasks = [TARGET, makeSnapshot("waiting", { status: "held" }), ENDED];
    render(<Harness calls={[]} tasks={tasks} />);
    const filters = within(openFilters());
    const running = filters.getByRole("button", { name: /Running/ });
    const held = filters.getByRole("button", { name: /Held/ });
    fireEvent.click(running);
    expect(document.querySelector('[data-task-id="waiting"]')?.getAttribute("data-filtered")).toBe("out");
    fireEvent.click(held);
    expect(running.getAttribute("aria-pressed")).toBe("true");
    expect(held.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(running);
    expect(running.getAttribute("aria-pressed")).toBe("false");
    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.keyDown(document, { key: "Escape" });
    expect(document.querySelector('[data-task-id="waiting"]')?.getAttribute("data-filtered")).toBeNull();
  });

  it("keeps a selected zero-count status filter available when a live task ends", () => {
    const view = render(<Harness calls={[]} tasks={[TARGET]} />);
    const filters = within(openFilters());
    fireEvent.click(filters.getByRole("button", { name: /Running/ }));
    view.rerender(<Harness calls={[]} tasks={[ENDED]} />);
    const empty = filters.getByRole("button", { name: /Running/, pressed: true });
    fireEvent.click(empty);
    expect(empty.getAttribute("aria-pressed")).toBe("false");
  });

  it("hides the Filter popover in List and states Hub, Worker, and slot facts", () => {
    render(<Harness calls={[]} />);

    const workers = screen.getByRole("tab", { name: "List" });
    const fleet = screen.getByRole("button", { name: /Workspace statistics/ });
    expect(fleet.getAttribute("title")).toContain("Hub live");
    expect(fleet.getAttribute("title")).toContain("1/1 Workers online");
    expect(fleet.getAttribute("title")).toContain("1/2 slots occupied");
    expect(screen.getByRole("button", { name: /^Filter Tasks$|^Filter, / })).toBeTruthy();

    fireEvent.click(workers);
    expect(screen.queryByRole("button", { name: /^Filter Tasks$|^Filter, / })).toBeNull();
    expect(screen.queryByRole("group", { name: "Canvas filters" })).toBeNull();
  });

  it("states an all-offline fleet once in the Workers entry", () => {
    const offline = ["a", "b", "c"].map(id => makeWorker(id, { name: id, online: false }));
    render(<Harness calls={[]} tasks={[OTHER]} workers={offline} />);
    const workers = screen.getByRole("button", { name: /Workers 0\/3/ });
    expect(workers.textContent).toContain("3 workers offline");
    expect((document.body.textContent?.match(/offline/gi) ?? [])).toHaveLength(1);
  });

  it("distinguishes a selected empty Space from the entire Hub and clears the saved narrowing", async () => {
    window.localStorage.setItem("myrlet.lastSpace", "general");
    render(<Harness calls={[]} tasks={[]} />);
    await screen.findByText("No Tasks in this Space");
    fireEvent.click(screen.getByRole("button", { name: "View all Tasks" }));
    expect(screen.getByText("No Tasks in any Space")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "View all Tasks" })).toBeNull();
    expect(window.localStorage.getItem("myrlet.lastSpace")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("main", { name: "Workspace" }));
  });

  it("explains an empty Active scope and returns directly to the finished Tasks in All", async () => {
    render(<Harness calls={[]} tasks={[ENDED]} />);

    openFilters();
    fireEvent.click(within(perspectiveGroup()).getByRole("button", { name: /Active/ }));
    expect(
      within(perspectiveGroup()).getByRole("button", { name: /Active/ }).getAttribute("aria-pressed"),
    ).toBe("true");

    /* All three assertions run: no early `return waitFor(...)`, whose trailing
       `expect`s would settle after the test already resolved. */
    await waitFor(() => {
      expect(screen.getByText("No loaded Tasks match the current filters")).toBeTruthy();
      expect(screen.queryByText("No Tasks in this Space")).toBeNull();
    });

    fireEvent.click(screen.getByRole("button", { name: "View all Tasks" }));

    // An outside pointer press would dismiss the popover; reopen if it closed.
    if (screen.queryByRole("dialog", { name: "Filters" }) === null) {
      openFilters();
    }
    expect(
      within(perspectiveGroup()).getByRole("button", { name: "All" }).getAttribute("aria-pressed"),
    ).toBe("true");
    expect(
      screen.getByText("No Tasks on the canvas"),
    ).toBeTruthy();
    expect(
      screen.getByRole("button", { name: /^History 1 finished/i }).getAttribute("aria-expanded"),
    ).toBe("true");
  });

  it("uses the finder hotkey and displays both platform shortcuts without a command palette", () => {
    render(<Harness calls={[]} />);

    expect(screen.getByRole("button", { name: "Search tasks" }).textContent).toMatch(/⌘K|Ctrl\+K/);
    expect(screen.queryByPlaceholderText(/search or jump/i)).toBeNull();

    fireEvent.keyDown(document, { key: "k", ctrlKey: true });
    fireEvent.keyDown(document, { key: "k", metaKey: true });
    expect(screen.queryByRole("dialog", { name: /command palette/i })).toBeNull();
    expect(screen.queryByText(/command palette/i)).toBeNull();

    fireEvent.keyDown(document, { key: "?" });
    const sheet = screen.getByRole("dialog", { name: "Keyboard shortcuts" });
    expect(within(sheet).queryByText(/command palette/i)).toBeNull();
    expect(within(sheet).getByText("⌘K")).toBeTruthy();
    expect(within(sheet).getByText("Ctrl+K")).toBeTruthy();
    expect(within(sheet).getByText("Fit canvas")).toBeTruthy();

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Keyboard shortcuts" })).toBeNull();
  });
});

describe("AuthenticatedWorkspace finder keyboard flow", () => {
  async function showList() {
    fireEvent.click(within(screen.getByRole("group", { name: "Task list panel" })).getByRole("button", { name: "Search tasks" }));
    await screen.findByRole("combobox");
  }

  it("finds a collapsed child and restores the collapsed outline after clearing search", async () => {
    const child = { ...OTHER, title: "Acceptance check", rootTaskId: TARGET.id, parentTaskId: TARGET.id, depth: 1 };
    render(<Harness calls={[]} tasks={[TARGET, child]} />);
    await showList();
    const list = within(await screen.findByRole("dialog", { name: "Task list" }));
    fireEvent.click(list.getByRole("button", { name: "Collapse all subtasks" }));
    expect(list.queryByText(child.title)).toBeNull();
    const input = list.getByRole("combobox");
    fireEvent.change(input, { target: { value: "acceptance" } });
    expect(list.getByRole("treeitem").textContent).toContain(child.title);
    fireEvent.change(input, { target: { value: "" } });
    expect(list.queryByText(child.title)).toBeNull();
    expect(list.getByRole("treeitem").getAttribute("aria-expanded")).toBe("false");
  });

  it("moves focus into a keyboard-opened detail and returns it to the List trigger on close", async () => {
    render(<Harness calls={[]} />);
    await showList();
    const row = document.querySelector<HTMLElement>('.list-panel-row[data-task-id="task-other"]');
    expect(row).not.toBeNull();
    act(() => row!.focus());
    fireEvent.keyDown(row!, { key: "Enter" });

    const panel = await screen.findByRole("dialog", { name: "Task workbench" });
    expect(panel).not.toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(panel));
    expect(screen.queryByRole("dialog", { name: "Task list" })).toBeNull();

    fireEvent.click(await screen.findByRole("button", { name: "Close workbench" }));
    await waitFor(() =>
      expect(document.activeElement).toBe(
        within(screen.getByRole("group", { name: "Task list panel" })).getByRole("button", { name: "Search tasks" }),
      ),
    );
  });

  it("opens the same modal from a pointer and restores focus after closing", async () => {
    render(<Harness calls={[]} />);
    await showList();
    const row = document.querySelector<HTMLElement>('.list-panel-row[data-task-id="task-other"]');
    const trigger = within(row!).getByRole("button", { name: /Open detail for/ });
    act(() => trigger.focus());
    const opener = document.activeElement;
    fireEvent.click(trigger);
    expect(await screen.findByRole("dialog", { name: "Task workbench" })).toBeTruthy();
    // The opener unmounts with the finder; the peek panel is a click target and
    // claims focus. A later close has no stale return target to jump to.
    expect((opener as HTMLElement).isConnected).toBe(false);
    fireEvent.click(await screen.findByRole("button", { name: "Close workbench" }));
    expect(document.querySelector(".bench")).toBeNull();
  });
});

describe("AuthenticatedWorkspace projection tabs", () => {
  it("chooses a concrete Space from Metrics without a global read or a second click", async () => {
    const client = new HubClient({ baseUrl: "" });
    vi.spyOn(client, "listSpaceMessages").mockResolvedValue({ messages: [], nextCursor: null });
    const fetch = vi.fn(async () => new Response(null, { status: 503 }));
    vi.stubGlobal("fetch", fetch);
    render(<Harness calls={[]} client={client} tasks={[]} adminAuthorization="denied" />);
    const metrics = () => screen.getByRole("button", { name: "Metrics" });
    fireEvent.click(metrics());
    const menu = screen.getByRole("menu", { name: "Choose a Space for Metrics" });
    expect(within(menu).queryByText("All Tasks")).toBeNull();
    expect(screen.queryByRole("dialog", { name: "Metrics" })).toBeNull();
    expect(fetch).not.toHaveBeenCalledWith(expect.stringContaining("/v1/stats/usage"), expect.anything());
    fireEvent.keyDown(menu, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(window.location.search).not.toContain("space=");
    fireEvent.click(metrics());
    fireEvent.click(screen.getByRole("menuitemradio", { name: /General, 0 tasks/ }));
    const dialog = await screen.findByRole("dialog", { name: "Metrics" });
    await waitFor(() => expect(fetch).toHaveBeenCalledWith(expect.stringContaining("/v1/stats/usage?spaceId=general"), expect.anything()));
    expect(window.location.search).toContain("space=general");
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(metrics()));
  });

  it.each(["running", "held"] as const)("releases the Active tasks popover before inspecting a %s row", async status => {
    const calls: (string | null)[] = [];
    render(<Harness calls={calls} tasks={[{ ...TARGET, status }]} />);
    const origin = screen.getByRole("button", { name: /Active tasks ·/ });
    fireEvent.click(origin);
    const popup = screen.getByRole("dialog", { name: /Active tasks in/ });
    const row = within(popup).getByRole("button");
    row.focus();
    fireEvent.click(row);
    const workbench = await screen.findByRole("dialog", { name: "Task workbench" });
    expect(origin.getAttribute("aria-expanded")).toBe("false");
    expect(popup.isConnected).toBe(false);
    expect(calls).toEqual([TARGET.id]);
    fireEvent.keyDown(workbench, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(origin));
  });

  it("returns from Metrics to its workspace trigger even when a pointer click did not focus it", async () => {
    window.history.replaceState(null, "", "/?space=general");
    render(<Harness calls={[]} />);
    const trigger = screen.getByRole("button", { name: "Metrics" });
    screen.getByRole("tab", { name: "Topology" }).focus();
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "Metrics" });
    fireEvent.click(await within(dialog).findByRole("tab", { name: "Capacity" }));
    expect(within(dialog).getByRole("tabpanel", { name: "Capacity" })).toBeTruthy();
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(dialog.isConnected).toBe(false);
  });

  it("skips repeated navigation without changing the shared route", () => {
    render(<Harness calls={[]} />);
    const skip = screen.getByRole("link", { name: "Skip to workspace" });
    const before = window.location.href;
    skip.focus();
    fireEvent.click(skip);
    expect(document.activeElement).toBe(screen.getByRole("main", { name: "Workspace" }));
    expect(window.location.href).toBe(before);
  });

  it("keeps one roving tab stop and moves selection with arrow keys", () => {
    render(<Harness calls={[]} />);
    const topology = screen.getByRole("tab", { name: "Topology" });
    const workers = screen.getByRole("tab", { name: "List" });
    expect(topology.tabIndex).toBe(0);
    expect(workers.tabIndex).toBe(-1);

    topology.focus();
    fireEvent.keyDown(topology, { key: "ArrowRight" });
    expect(workers.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tabpanel", { name: "List" }).id).toBe(workers.getAttribute("aria-controls"));
    expect(workers.tabIndex).toBe(0);
    expect(topology.tabIndex).toBe(-1);
    expect(document.activeElement).toBe(workers);

    fireEvent.keyDown(workers, { key: "ArrowRight" });
    expect(topology.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(topology);

    fireEvent.keyDown(topology, { key: "End" });
    expect(workers.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(workers);

    fireEvent.keyDown(workers, { key: "Home" });
    expect(topology.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(topology);
  });
});

describe("AuthenticatedWorkspace jumpToTask", () => {
  function openFilters(): HTMLElement {
    fireEvent.click(screen.getByRole("button", { name: /^Filter Tasks$|^Filter, / }));
    return screen.getByRole("dialog", { name: "Filters" });
  }

  function showTopology(): void {
    fireEvent.click(screen.getByRole("tab", { name: "Topology" }));
  }

  it("keeps the canvas filtering intact when opening an excluded task from a Worker Slot", async () => {
    const calls: (string | null)[] = [];
    render(<Harness calls={calls} />);

    openFilters();
    fireEvent.click(
      within(screen.getByRole("group", { name: "Focus perspective" })).getByRole("button", {
        name: /Active/,
      }),
    );

    const statusMenu = screen.getByRole("group", { name: "Filter by status" });
    const queuedOption = within(statusMenu).getByRole("button", {
      name: /Queued/,
    });
    // The filter menu teaches the mapping: shared 16px icon plus visible label.
    expect(queuedOption.querySelector('svg.status-icon[data-status="queued"]')).not.toBeNull();
    expect(within(queuedOption).getByText("Queued")).toBeTruthy();
    fireEvent.click(queuedOption);
    expect(within(screen.getByRole("group", { name: "Filter by status" })).getByRole("button", { name: /Queued/, pressed: true })).toBeTruthy();
    // Perspective + one status = two non-default filters on the Filter trigger.
    expect(
      screen.getByRole("button", { name: "Filter, 2 non-default filters" }),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole("tab", { name: "List" }));
    const panel = await screen.findByRole("region", { name: "Task groups" });
    expect(panel).not.toBeNull();
    // List has no status narrowing of its own.
    expect(screen.queryByRole("button", { name: /^Filter Tasks$|^Filter, / })).toBeNull();
    fireEvent.click(await within(panel as HTMLElement).findByText("Filtered target"));

    await waitFor(() => expect(calls).toContain(TARGET.id));

    fireEvent.click(await screen.findByRole("button", { name: "Close workbench" }));
    showTopology();
    openFilters();
    expect(within(screen.getByRole("group", { name: "Filter by status" })).getByRole("button", { name: /Queued/, pressed: true })).toBeTruthy();
    expect(calls.at(-1)).toBeNull();
  });

  it("preserves the current narrowing when the jumped-to Task is already visible", async () => {
    const calls: (string | null)[] = [];
    render(<Harness calls={calls} />);

    openFilters();
    fireEvent.click(
      within(screen.getByRole("group", { name: "Focus perspective" })).getByRole("button", {
        name: /Active/,
      }),
    );

    const statusMenu = screen.getByRole("group", { name: "Filter by status" });
    fireEvent.click(
      within(statusMenu).getByRole("button", { name: /Running/ }),
    );
    expect(within(screen.getByRole("group", { name: "Filter by status" })).getByRole("button", { name: /Running/, pressed: true })).toBeTruthy();

    fireEvent.click(screen.getByRole("tab", { name: "List" }));
    const panel = await screen.findByRole("region", { name: "Task groups" });
    fireEvent.click(await within(panel).findByText("Filtered target"));

    await waitFor(() => expect(calls).toContain(TARGET.id));

    // TARGET was visible under Active + Running, so neither is cleared.
    fireEvent.click(await screen.findByRole("button", { name: "Close workbench" }));
    showTopology();
    openFilters();
    expect(within(screen.getByRole("group", { name: "Filter by status" })).getByRole("button", { name: /Running/, pressed: true })).toBeTruthy();
    expect(
      within(screen.getByRole("group", { name: "Focus perspective" }))
        .getByRole("button", { name: /Active/ })
        .getAttribute("aria-pressed"),
    ).toBe("true");
    expect(calls.at(-1)).toBeNull();
  });
});

describe("AuthenticatedWorkspace Worker administration", () => {
  it("dismisses statistics when opening Workers and returns to its trigger", async () => {
    render(<Harness calls={[]} tasks={[TARGET]} />);
    const trigger = screen.getByRole("button", { name: /Workspace statistics/ });
    fireEvent.click(trigger);
    const statistics = await screen.findByRole("dialog", { name: "Workspace statistics" });
    fireEvent.click(within(statistics).getByRole("button", { name: "Manage workers" }));
    const workers = await screen.findByRole("dialog", { name: "Workers and pairing" });
    await waitFor(() => expect(statistics.isConnected).toBe(false));
    fireEvent.keyDown(workers, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
  });

  async function openWorkers() {
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    fireEvent.click(screen.getByRole("button", { name: "Manage workers" }));
    return screen.findByRole("dialog", { name: "Workers and pairing" });
  }

  async function showList() {
    const viewSwitch = screen.getByRole("group", { name: "Task list panel" });
    fireEvent.click(within(viewSwitch).getByRole("button", { name: "Search tasks" }));
    await screen.findByRole("combobox");
  }

  it("offers administrative actions only when Admin authority is confirmed", async () => {
    render(<Harness calls={[]} adminAuthorization="confirmed" />);

    const panel = await openWorkers();
    expect(panel).not.toBeNull();
    expect(await within(panel).findByRole("button", { name: /Pair worker/i })).toBeTruthy();
    fireEvent.click(within(panel).getByRole("option"));
    expect(within(panel).getByLabelText("More actions")).toBeTruthy();
  });

  it("keeps an Owner session read-only while ordinary Task reads still work", async () => {
    const calls: (string | null)[] = [];
    render(
      <Harness
        calls={calls}
        adminAuthorization="denied"
        settings={null}
        settingsError="The Admin Bearer Token is required for this operation."
      />,
    );

    const card = document.querySelector<HTMLElement>('.atlas-node[data-task-id="task-target"]');
    expect(card).not.toBeNull();
    fireEvent.click(card as HTMLElement);
    await waitFor(() => expect(calls).toContain(TARGET.id));

    fireEvent.click(await screen.findByRole("button", { name: "Close workbench" }));
    const panel = await openWorkers();
    fireEvent.click(within(panel).getByRole("option"));
    expect(within(panel).queryByRole("button", { name: /Pair worker/i })).toBeNull();
    expect(within(panel).queryByLabelText("More actions")).toBeNull();
    expect(within(panel).queryByRole("button", { name: /^Approve/i })).toBeNull();
    await act(async () => { await Promise.resolve(); });
    // The policy failure is not turned into a Workers-surface error.
    expect(panel.textContent).not.toContain("Admin Bearer Token is required");
  });

  it("fails closed on a transient Settings failure and recovers when Admin is confirmed", async () => {
    const view = render(
      <Harness
        calls={[]}
        adminAuthorization="unknown"
        settings={null}
        settingsError="The Hub could not be reached."
      />,
    );

    await showList();
    expect(document.querySelector('.list-panel-row[data-task-id="task-target"]')).not.toBeNull();

    fireEvent.keyDown(screen.getByRole("combobox"), {key:"Escape"});
    let panel = await openWorkers();
    expect(within(panel).queryByRole("button", { name: /Pair worker/i })).toBeNull();

    // A later successful Admin-only read confirms authority and enables the
    // same open surface in place.
    view.rerender(
      <Harness
        calls={[]}
        adminAuthorization="confirmed"
        settings={{ requireWorkerApproval: false }}
        settingsError={null}
      />,
    );
    panel = document.querySelector(".bench") as HTMLElement;
    expect(await within(panel).findByRole("button", { name: /Pair worker/i })).toBeTruthy();
  });
});

describe("AuthenticatedWorkspace sign-out guard", () => {
  it("disables the retry while a sign-out request is pending", () => {
    render(
      <Harness
        calls={[]}
        logoutError="Sign-out failed (HTTP 503). Retry to end the session."
        logoutPending
      />,
    );

    const retry = screen.getByRole("button", { name: "Retry sign-out" });
    expect(retry.hasAttribute("disabled")).toBe(true);
  });

  it("re-enables the retry once the request settles", () => {
    render(
      <Harness
        calls={[]}
        logoutError="Sign-out failed (HTTP 503). Retry to end the session."
        logoutPending={false}
      />,
    );

    const retry = screen.getByRole("button", { name: "Retry sign-out" });
    expect(retry.hasAttribute("disabled")).toBe(false);
  });

  it("disables the Settings Disconnect action while a sign-out is pending", () => {
    render(<Harness calls={[]} logoutPending />);

    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    const disconnect = screen.getByRole("button", { name: /Disconnect/ });
    expect(disconnect.hasAttribute("disabled")).toBe(true);
  });
});

it("only loads Inbox for a confirmed Admin and immediately discards it after access loss", async () => {
  const client = new HubClient({ baseUrl: "" });
  const list = vi.spyOn(client, "listInbox").mockResolvedValue({
    messages: [{ id: "sample", senderWorkerId: WORKER.workerId, taskId: "task-id", markdown: "Review handoff",
      createdAtMs: 1, readAtMs: null }], nextCursor: null,
  });
  const app = (adminAuthorization: "confirmed" | "denied" | "unknown") => (
    <Harness calls={[]} client={client} tasks={[]} adminAuthorization={adminAuthorization} />
  );
  const view = render(app("unknown"));
  expect(screen.queryByRole("button", { name: "Inbox" })).toBeNull();
  expect(list).not.toHaveBeenCalled();
  view.rerender(app("confirmed"));
  const trigger = screen.getByRole("button", { name: "Inbox" });
  await waitFor(() => expect(trigger.hasAttribute("data-unread")).toBe(true));
  fireEvent.click(trigger);
  const panel = await screen.findByRole("dialog", { name: "Inbox" });
  fireEvent.click(within(panel).getByRole("button", { name: /Review handoff/ }));
  expect(within(panel).getByRole("button", { name: "Mark read for all" })).toBeTruthy();
  view.rerender(app("denied"));
  expect(screen.queryByRole("dialog", { name: "Inbox" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Inbox" })).toBeNull();
  expect(list).toHaveBeenCalledTimes(1);
});

it("returns from worker inspection to the same queued task, tab and keyboard target", async () => {
  const calls: (string | null)[] = [];
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listInbox").mockResolvedValue({ messages: [], nextCursor: null });
  vi.spyOn(client, "getTaskEligibility").mockResolvedValue({ taskId: OTHER.id, claimable: true, blockedBy: [], diagnostics: {
    onlineEligibleWorkerCount: 0, missingCapabilities: [], workerWithPreferredExecutorKindOnline: null, queuedForMs: 3200,
  } });
  render(<Harness calls={calls} client={client} tasks={[OTHER, TARGET]} />);
  fireEvent.click(screen.getByRole("button", { name: /Other visible — Queued/ }));
  const inspect = await screen.findByRole("button", { name: "Inspect workers" });
  inspect.focus();
  fireEvent.click(inspect);
  const workers = await screen.findByRole("dialog", { name: "Workers and pairing" });
  fireEvent.click(within(workers).getByRole("button", { name: "Back to task" }));
  await waitFor(() => expect(document.activeElement).toBe(inspect));
  expect(screen.getByRole("tabpanel", { name: "Overview" })).toBeTruthy();
  expect(calls).toEqual([OTHER.id]);

  fireEvent.click(inspect);
  fireEvent.click(await screen.findByRole("button", { name: "Filtered target" }));
  fireEvent.click(screen.getByRole("button", { name: "Back to Workers" }));
  fireEvent.click(screen.getByRole("button", { name: "Back to task" }));
  expect(await screen.findByRole("button", { name: "Inspect workers" })).toBeTruthy();
  expect(calls).toEqual([OTHER.id, TARGET.id, null, OTHER.id]);
});

it("keeps a linked Chat Space even before it appears in the catalog", async () => {
  window.history.replaceState(null, "", "/?space=linked&panel=chat");
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listSpaceMessages").mockResolvedValue({ messages: [], nextCursor: null });
  render(<Harness calls={[]} client={client} adminAuthorization="denied" />);
  await screen.findByRole("log", { name: "Messages in linked" });
  expect(new URLSearchParams(window.location.search).get("space")).toBe("linked");
});

it("keeps Topology interactive across drawer switches and locates an active handle without opening its reader", async () => {
  const calls: (string | null)[] = [];
  const client = new HubClient({baseUrl: ""});
  const target = { ...TARGET, handle: "review-a", spaceId: "busy" };
  vi.spyOn(client, "listInbox").mockResolvedValue({ messages: [], nextCursor: null });
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  vi.spyOn(client, "listSpaceMessages").mockResolvedValue({ nextCursor: null, messages: [{
    id: "msg_a", senderKind: "admin", spaceId: "busy", createdAtMs: 100, visibility: "space", inInbox: false,
    markdown: "Check @review-a", mentions: ["review-a"], deliveries: [{target: "review-a", outcome: "appended", requestId: `chat_msg_a_${target.id}`}],
  }] });
  vi.spyOn(client, "getDocument").mockResolvedValue({ id: "space:busy:board", spaceId: "busy", revision: 0, updatedAtMs: null, updatedBy: null, markdown: "" });
  render(<Harness calls={calls} client={client} tasks={[OTHER, target]} adminAuthorization="confirmed" />);
  fireEvent.click(screen.getByRole("button", { name: "Space Chat" }));
  const log = await screen.findByRole("log", {name: "Messages in busy"});
  expect(new URLSearchParams(window.location.search).get("space")).toBe("busy");
  fireEvent.click(await within(log).findByRole("button", { name: "@review-a" }));
  expect(screen.getByRole("button", { name: /Filtered target — Running/ }).getAttribute("aria-pressed")).toBe("true");
  expect(calls).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "Board and Memory" }));
  await waitFor(() => expect(client.getDocument).toHaveBeenCalledWith("space:busy:board", expect.any(AbortSignal)));
  expect(screen.queryByRole("dialog", { name: "Space Chat" })).toBeNull();
  await screen.findByText("No content yet.");
  fireEvent.click(screen.getByRole("button", { name: "Inbox" }));
  expect(await screen.findAllByRole("dialog")).toHaveLength(1);
  fireEvent.keyDown(document, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("shows a dismissible in-memory digest after 30 minutes away without persisting visit state", () => {
  vi.useFakeTimers();
  const start = 1_700_000_000_000;
  vi.setSystemTime(start);
  let hidden = false;
  const hiddenSpy = vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  const setItem = vi.spyOn(Storage.prototype, "setItem");
  try {
    const completed = { ...ENDED, finishedAtMs: start + 1000, createdAtMs: start };
    render(<Harness calls={[]} tasks={[completed]} adminAuthorization="denied" />);
    expect(screen.queryByRole("navigation", { name: "Needs attention" })).toBeNull();
    expect(screen.queryByText(/While you were away/)).toBeNull();

    hidden = true;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    act(() => {
      vi.setSystemTime(start + 3600000);
    });
    hidden = false;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });

    fireEvent.click(screen.getByRole("button", { name: /While you were away.*1 finished/ }));
    expect(screen.getByText(/Finished · Ended visible/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Dismiss digest" }));
    expect(screen.queryByText(/While you were away/)).toBeNull();
    expect(setItem).not.toHaveBeenCalled();
    expect(localStorage.getItem("myrlet.lastVisitedAt")).toBeNull();
  } finally {
    hiddenSpy.mockRestore();
    setItem.mockRestore();
    vi.useRealTimers();
  }
});

describe("AuthenticatedWorkspace Schedules boundary", () => {
  it("keeps Schedules monitoring read-only for a confirmed Admin and points authoring to CLI/Owner Agent", async () => {
    const client = new HubClient({ baseUrl: "" });
    const listSchedules = vi.spyOn(client, "listSchedules").mockResolvedValue({
      schedules: [{
        id: "sched-ui",
        name: "Nightly audit",
        enabled: true,
        nextTriggerAtMs: 1_700_003_600_000,
        repeatEverySeconds: 86400,
        createdByWorkerId: null,
        createdAtMs: 1_700_000_000_000,
        updatedAtMs: 1_700_000_000_000,
        definition: { title: "Audit", prompt: "Check logs", spaceId: "general" },
      }],
    });
    render(<Harness calls={[]} client={client} adminAuthorization="confirmed" />);

    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    fireEvent.click(screen.getByRole("button", { name: "Schedules" }));
    expect((await screen.findAllByText("Nightly audit")).length).toBeGreaterThan(0);
    expect(screen.getByText(/Read-only monitoring/)).toBeTruthy();
    expect(document.querySelector("select")).toBeNull();
    expect(screen.queryByRole("button", { name: /New Schedule|Create Schedule|Pause|Resume|Delete/ })).toBeNull();
    expect(document.body.textContent).toContain("myrlet update schedule:sched-ui --schedule-enabled false");
    expect(document.body.textContent).toContain("myrlet delete schedule:sched-ui");
    expect(listSchedules).toHaveBeenCalled();
  });
});

it("separates Disconnect from browser shortcuts without offering admin navigation to a denied session", () => {
  render(<Harness calls={[]} tasks={[]} adminAuthorization="denied" />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  const disconnect = screen.getByRole("button", { name: "Disconnect" });
  expect(disconnect.parentElement).not.toBe(screen.getByRole("button", { name: "Keyboard shortcuts" }).parentElement);
  expect(screen.queryByRole("menu")).toBeNull();
  expect(screen.getAllByRole("dialog")).toHaveLength(1);
  const nav = within(screen.getByRole("navigation", { name: "Settings sections" }));
  expect(nav.getAllByRole("group")).toHaveLength(3);
  expect(nav.getAllByRole("button", { name: "Roles" })).toHaveLength(1);
  expect(nav.queryByRole("button", { name: "Admin access" })).toBeNull();
  expect(within(screen.getByRole("group", { name: "Appearance" })).getAllByRole("button").map(item => item.textContent))
    .toEqual(["System", "Light", "Dark"]);
});

it("shows the Hub version and optional revision in the Settings footer", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "remoteMcpStatus").mockResolvedValue("Enabled");
  const health = vi.spyOn(client, "health").mockResolvedValue({
    status: "ok", version: "0.1.0", revision: "0123456789abcdef0123456789abcdef01234567",
  });
  render(<Harness calls={[]} client={client} tasks={[]} adminAuthorization="denied" />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(await screen.findByText("Hub 0.1.0 · 0123456")).toBeTruthy();
  expect(screen.getByTitle("Revision 0123456789abcdef0123456789abcdef01234567")).toBeTruthy();
  expect(health).toHaveBeenCalled();
});

it("omits the Hub version line when the health build identity is unavailable", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "remoteMcpStatus").mockResolvedValue("Enabled");
  vi.spyOn(client, "health").mockRejectedValue(new Error("offline"));
  render(<Harness calls={[]} client={client} tasks={[]} adminAuthorization="denied" />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(await screen.findByText(/Remote MCP · Enabled/)).toBeTruthy();
  expect(screen.getByText("This Browser")).toBeTruthy();
  expect(screen.getByText("Spaces & Work")).toBeTruthy();
  expect(screen.getByText("Hub Configuration")).toBeTruthy();
  expect(screen.queryByRole("menuitemcheckbox", { name: "Require Worker approval" })).toBeNull();
  expect(screen.queryByText(/^Hub /, { selector: ".settings-environment-version" })).toBeNull();
});

it("restricts delivery receipts to confirmed Admin sessions", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listInbox").mockResolvedValue({ messages: [], nextCursor: null });
  vi.spyOn(client, "remoteMcpStatus").mockResolvedValue("Enabled");
  vi.spyOn(client, "health").mockResolvedValue({ status: "ok", version: "0.1.0" });
  const load = vi.spyOn(client, "listWebhookDeliveries").mockResolvedValue({ deliveries: [] });
  const app = (adminAuthorization: "confirmed" | "denied") => (
    <Harness calls={[]} client={client} tasks={[]} adminAuthorization={adminAuthorization} />
  );
  const view = render(app("denied"));
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(await screen.findByText(/Remote MCP · Enabled/)).toBeTruthy();
  expect(screen.queryByText("Webhooks")).toBeNull();
  expect(load).not.toHaveBeenCalled();
  view.rerender(app("confirmed"));
  fireEvent.click(await screen.findByText("Webhooks"));
  await screen.findByText("No recent delivery receipts.");
  view.rerender(app("denied"));
  expect(screen.queryByRole("dialog", { name: "Webhooks & deliveries" })).toBeNull();
});

it("keeps task navigation in a single modal and returns to the original canvas card", async () => {
  const calls: (string | null)[] = [];
  render(<Harness calls={calls} />);
  const trigger = screen.getByRole("button", { name: /Filtered target — Running/ });
  act(() => trigger.focus());
  fireEvent.click(trigger);
  const dialog = await screen.findByRole("dialog", { name: "Task workbench" });
  expect(dialog.getAttribute("aria-modal")).toBe("true");
  expect(dialog.closest(".workspace-stage")).toBeNull();
  expect(trigger.isConnected).toBe(true);
  fireEvent.keyDown(dialog, { key: "j" });
  expect(screen.getByRole("dialog", { name: "Task workbench" })).toBe(dialog);
  fireEvent.keyDown(dialog, { key: "Escape" });
  await waitFor(() => expect(document.activeElement).toBe(trigger));
  expect(calls).toEqual([TARGET.id, OTHER.id, null]);
});

it("keeps the underlying canvas mounted and returns from Board to the selected projection", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listInbox").mockResolvedValue({ messages: [], nextCursor: null });
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  vi.spyOn(client, "getDocument").mockResolvedValue({ id: "space:general:board", spaceId: "general", revision: 1,
    updatedAtMs: null, updatedBy: null, markdown: "# Read the board" });
  const view = render(<Harness calls={[]} client={client} />);
  const canvas = view.container.querySelector(".workspace-split")!;
  const open = screen.getByRole("button", { name: "Board and Memory" });
  fireEvent.click(open);
  await screen.findByText("Read the board");
  expect(canvas.hasAttribute("inert")).toBe(true);
  expect(screen.getByRole("region", { name: "Board & Memory" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Edit" }));
  expect(open.closest("[inert]")).toBeTruthy();
  const editor = within(screen.getByRole("region", { name: "Board & Memory" })).getByRole("textbox");
  fireEvent.change(editor, { target: { value: "Unpublished board" } });
  fireEvent.keyDown(editor, { key: "k", ctrlKey: true });
  fireEvent.keyDown(editor, { key: "k", metaKey: true });
  fireEvent.keyDown(editor, { key: "Escape" });
  fireEvent.click(await screen.findByRole("button", { name: "Keep editing" }));
  expect(screen.getByDisplayValue("Unpublished board")).toBe(editor);
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  fireEvent.click(screen.getByRole("button", { name: "Discard" }));
  expect(open.closest("[inert]")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Close workbench" }));
  expect(canvas.hasAttribute("inert")).toBe(false);
  expect(view.container.querySelector(".workspace-split")).toBe(canvas);
  fireEvent.click(open);
  await screen.findByText("Read the board");
  fireEvent.click(screen.getByRole("tab", { name: "List" }));
  expect(screen.queryByRole("region", { name: "Board & Memory" })).toBeNull();
  expect(view.container.querySelector(".workspace-split")).toBe(canvas);
  expect(canvas.getAttribute("data-projection")).toBe("list");
});

it("hides the redundant bottom History bar in List when unarchived tasks exist", () => {
  render(<Harness calls={[]} tasks={[TARGET, ENDED]} />);
  fireEvent.click(screen.getByRole("tab", { name: "List" }));
  expect(screen.queryByRole("button", { name: /^History/ })).toBeNull();
  expect(screen.getByText("Ended visible")).toBeTruthy();
});

it("keeps Topology History in place across Inbox and returns focus to the original row", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listInbox").mockResolvedValue({ messages: [{
    id: "message", taskId: TARGET.id, senderWorkerId: WORKER.workerId, markdown: "Review handoff",
    createdAtMs: 1, readAtMs: null,
  }], nextCursor: null });
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  render(<Harness calls={[]} client={client} tasks={[TARGET, ENDED]} />);
  fireEvent.click(screen.getByRole("tab", { name: "Topology" }));
  fireEvent.click(screen.getByRole("button", { name: /^History/ }));
  fireEvent.click(screen.getByRole("button", { name: "Search history" }));
  const search = screen.getByRole("searchbox") as HTMLInputElement;
  fireEvent.change(search, { target: { value: "Ended" } });
  fireEvent.keyDown(search, { key: "ArrowDown" });
  const row = document.querySelector(".history-ledger-row")!;
  const body = document.querySelector(".history-ledger-body")!;
  body.scrollTop = 56;
  fireEvent.click(screen.getByRole("button", { name: "Inbox" }));
  const inbox = await screen.findByRole("dialog", { name: "Inbox" });
  fireEvent.click(within(inbox).getByRole("button", {name: "Minimize Inbox"}));
  expect(document.activeElement).toBe(row);
  fireEvent.click(within(inbox).getByRole("button", {name: "Restore Inbox"}));
  fireEvent.click(await within(inbox).findByRole("button", { name: /Review handoff/ }));
  const source = within(inbox).getByRole("button", { name: "Open task Filtered target" });
  // A lazy inspector can mount after the inert list has already dropped focus.
  act(() => (document.activeElement as HTMLElement)?.blur());
  fireEvent.click(source);
  const inspector = await screen.findByRole("dialog", { name: "Task workbench" });
  fireEvent.keyDown(inspector, { key: "Escape" });
  await waitFor(() => expect(document.activeElement).toBe(source));
  fireEvent.keyDown(source, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Inbox" })).toBeNull());
  expect(document.activeElement).toBe(row);
  expect(screen.getByRole("searchbox")).toBe(search);
  expect(search.value).toBe("Ended");
  expect(body.scrollTop).toBe(56);
});

it("returns from the finder to the same History search, row, scroll and archive scope", async () => {
  const archived = makeSnapshot("older", { status: "finished", title: "Ended earlier", archivedAtMs: 10 });
  render(<Harness calls={[]} tasks={[TARGET, ENDED, archived]} />);
  const toggle = screen.getByRole("button", { name: /^History/ });
  fireEvent.click(toggle);
  const include = screen.getByRole("button", { name: "Include archived (1)" });
  fireEvent.click(include);
  fireEvent.click(screen.getByRole("button", { name: "Search history" }));
  const search = screen.getByRole("searchbox") as HTMLInputElement;
  fireEvent.change(search, { target: { value: "Ended" } });
  fireEvent.keyDown(search, { key: "j" });
  expect(document.activeElement).toBe(search);
  fireEvent.keyDown(search, { key: "ArrowDown" });
  const rows = document.querySelectorAll<HTMLButtonElement>(".history-ledger-row");
  expect(document.activeElement).toBe(rows[0]);
  fireEvent.keyDown(rows[0], { key: "j" });
  expect(document.activeElement).toBe(rows[1]);
  const body = document.querySelector(".history-ledger-body")!;
  body.scrollTop = 120;
  fireEvent.keyDown(rows[1], { key: "k", metaKey: true });
  const finder = await screen.findByRole("combobox");
  fireEvent.keyDown(finder, { key: "Escape" });
  await waitFor(() => expect(document.activeElement).toBe(rows[1]));
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  expect(include.getAttribute("aria-pressed")).toBe("true");
  expect(search.value).toBe("Ended");
  expect(body.scrollTop).toBe(120);
  fireEvent.keyDown(rows[1], { key: "k" });
  expect(document.activeElement).toBe(rows[0]);
});

async function openSlots() {
  fireEvent.click(await screen.findByRole("radio", { name: "Worker" }));
  fireEvent.click(screen.getByRole("button", { name: "Slots and timeline" }));
  await screen.findByRole("region", { name: "Slot timeline" });
}

it("keeps a fixed Timeline range across projection changes, including fixed 12h", async () => {
  render(<Harness calls={[]} />);
  const workers = screen.getByRole("tab", { name: "List" });
  fireEvent.click(workers);
  await openSlots();
  expect(screen.getByRole("button", { name: "Slots", pressed: true })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Timeline" }));
  for (const name of ["2h", "12h", "Auto-fit"]) {
    fireEvent.click(screen.getByRole("button", { name }));
    fireEvent.click(screen.getByRole("tab", { name: "Topology" }));
    fireEvent.click(workers);
    expect(screen.getByRole("button", { name, pressed: true })).toBeTruthy();
  }
});

it("filters archived tasks locally and includes them when the archive toggle is enabled", async () => {
  const archived = { ...ENDED, archivedAtMs: 10, title: "Markdown report" };
  render(<Harness calls={[]} tasks={[OTHER, archived]} adminAuthorization="denied" />);
  fireEvent.click(screen.getByRole("button", { name: "Search tasks" }));
  const input = await screen.findByRole("combobox");
  fireEvent.change(input, { target: { value: "Markdown" } });
  expect(screen.queryByRole("treeitem")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Include archived (1)" }));
  expect(screen.getAllByRole("treeitem")).toHaveLength(1);
  expect(screen.getByText("Archived")).toBeTruthy();
});

it("reads the existing Board offsets and keeps the operator's camera across projection changes", () => {
  const key = "myrlet.atlas.positions";
  const saved = JSON.stringify({ [TARGET.id]: { x: 48, y: 24 } });
  const width = vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(1440);
  const height = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(900);
  try {
    localStorage.setItem(key, saved);
    const view = render(<Harness calls={[]} tasks={[TARGET]} />);
    const node = () => view.container.querySelector<HTMLElement>(".atlas-node")!;
    const camera = () => view.container.querySelector<HTMLElement>(".atlas-world")!.style.transform;
    const offset = node().style.transform;
    const before = camera();
    fireEvent.wheel(view.container.querySelector(".atlas-stage")!, { deltaY: 80 });
    const moved = camera();
    expect(moved).not.toBe(before);
    fireEvent.click(screen.getByRole("tab", { name: "List" }));
    fireEvent.click(screen.getByRole("tab", { name: "Topology" }));
    expect(camera()).toBe(moved);
    expect(node().style.transform).toBe(offset);
    fireEvent.click(screen.getByRole("button", { name: "More canvas tools" }));
    expect(screen.getByRole("button", { name: "Arrange tasks" }).title).toContain("reset manual positions");
    expect(localStorage.getItem(key)).toBe(saved);
  } finally {
    localStorage.removeItem(key);
    width.mockRestore();
    height.mockRestore();
  }
});

it("distinguishes parallel handoffs on the same PR and preserves untagged messages in task order", async () => {
  const client = new HubClient({ baseUrl: "" });
  const tasks = ["builder", "author", "reviewer"].map(handle => makeSnapshot(handle, {
    status: "running", spaceId: "busy", handle,
  }));
  const messages = ["[review-requested] #43 UI pass", "Unrelated note", "[approved] #43 API pass"].map((markdown, i) => ({
    id: `msg_${i}`, senderKind: "task" as const, spaceId: "busy", createdAtMs: 100 + i,
    visibility: "space" as const, inInbox: false, taskId: i === 2 ? "author" : "builder", markdown,
    mentions: [], deliveries: i === 1 ? [] : [{ target: "reviewer", outcome: "appended" as const, requestId: `chat_msg_${i}_reviewer` }],
  }));
  vi.spyOn(client, "listSpaceMessages").mockResolvedValue({ nextCursor: null, messages });
  render(<Harness calls={[]} client={client} tasks={tasks} adminAuthorization="denied" />);
  fireEvent.click(screen.getByRole("button", { name: "Space Chat" }));
  fireEvent.click(await screen.findByRole("button", { name: /Recent handoffs 2/ }));
  const handoffs = within(screen.getByRole("navigation", { name: "Recent handoffs" }));
  expect(handoffs.getAllByText("PR #43")).toHaveLength(2);
  const log = within(screen.getByRole("log"));
  await log.findByText("Unrelated note");
  expect(log.getAllByRole("article")).toHaveLength(3);
  fireEvent.click(screen.getByRole("button", { name: "Handoffs" }));
  expect(log.queryByText("Unrelated note")).toBeNull();
  fireEvent.click(log.getByRole("button", { name: "@builder" }));
  fireEvent.click(screen.getByRole("button", { name: "Selected task" }));
  await log.findByText("Unrelated note");
  const rows = log.getAllByRole("article");
  expect(rows).toHaveLength(2);
  expect(rows[0].textContent).toContain("UI pass");
  expect(rows[1].textContent).toContain("Unrelated note");
});

it("turns high-signal stream alerts into actionable navigation Toasts without overwriting state", async () => {
  const calls: (string | null)[] = [];
  const alerts: HubNotificationAlert[] = [
    {
      id: "1", kind: "task.finished", message: "Task finished · task-target", tone: "neutral",
      target: { kind: "task", taskId: TARGET.id },
    },
    {
      id: "2", kind: "task.failed", message: "Task failed · task-other", tone: "error",
      target: { kind: "task", taskId: OTHER.id },
    },
    {
      id: "3", kind: "inbox.attention_required", message: "Decision requested · task-target", tone: "neutral",
      target: { kind: "inbox", taskId: TARGET.id, messageId: "msg-1" },
    },
    {
      id: "4", kind: "chat.owner_mentioned", message: "Owner mentioned · general", tone: "neutral",
      target: { kind: "chat", spaceId: "general", messageId: "msg-2" },
    },
    {
      id: "5", kind: "worker.pending_approval", message: "Worker pending approval · builder", tone: "neutral",
      target: { kind: "workers", workerId: WORKER.workerId },
    },
    {
      id: "6", kind: "worker.offline", message: "Worker offline · builder", tone: "error",
      target: { kind: "workers", workerId: WORKER.workerId },
    },
  ];
  const notify = vi.fn();
  render(<Harness calls={calls} notificationAlerts={alerts} notify={notify} />);
  await waitFor(() => expect(notify).toHaveBeenCalledTimes(6));
  const labels = notify.mock.calls.map((call) => call[2]?.label);
  expect(labels).toEqual([
    "Open Task", "Open Task", "Open Inbox", "Open Space Chat", "Open Workers", "Open Workers",
  ]);
  expect(notify.mock.calls[1][1]).toBe("error");

  act(() => notify.mock.calls[0][2]?.onAction());
  expect(calls).toContain(TARGET.id);

  act(() => notify.mock.calls[2][2]?.onAction());
  expect(useWorkspaceStore.getState().surface).toMatchObject({
    kind: "inbox", taskId: TARGET.id, messageId: "msg-1",
  });

  act(() => notify.mock.calls[3][2]?.onAction());
  expect(useWorkspaceStore.getState().surface).toMatchObject({
    kind: "chat", source: { id: "msg-2", spaceId: "general" },
  });

  act(() => notify.mock.calls[4][2]?.onAction());
  expect(useWorkspaceStore.getState().surface).toMatchObject({
    kind: "workers", workerId: WORKER.workerId,
  });
});

it("keeps notification deduplication across workspace remounts", async () => {
  const announced = new Set<string>();
  const notify = vi.fn();
  const alerts: HubNotificationAlert[] = [{
    id: "stable-alert",
    kind: "task.finished",
    message: "Task finished · task-target",
    tone: "neutral",
    target: { kind: "task", taskId: TARGET.id },
  }];
  const first = render(
    <Harness
      calls={[]}
      notificationAlerts={alerts}
      notify={notify}
      announcedNotifications={announced}
    />,
  );
  await waitFor(() => expect(notify).toHaveBeenCalledTimes(1));
  first.unmount();
  render(
    <Harness
      calls={[]}
      notificationAlerts={alerts}
      notify={notify}
      announcedNotifications={announced}
    />,
  );
  expect(notify).toHaveBeenCalledTimes(1);
  expect(notify.mock.calls[0][3]).toBe("stable-alert");
});

it("keeps the covered canvas inert when switching Space under Inbox", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listInbox").mockResolvedValue({ messages: [], nextCursor: null });
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  const width = vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(390);
  try {
    const { container } = render(<Harness calls={[]} tasks={[TARGET, { ...ENDED, spaceId: "release" }]} client={client} />);
    fireEvent.click(screen.getByRole("button", { name: "Inbox" }));
    await screen.findByRole("dialog", { name: "Inbox" });
    const board = container.querySelector(".view-body");
    fireEvent.click(screen.getByRole("button", { name: /Choose Space/ }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: /release, 1 task/ }));
    expect(container.querySelector(".view-body")).not.toBe(board);
    expect(container.querySelector<HTMLElement>(".workspace-task-surface")?.inert).toBe(true);
  } finally {
    width.mockRestore();
  }
});

it("restores grouped List links, keyboard selection and workbench order without reopening the finder", async () => {
  window.history.replaceState(null, "", "/?view=list&group=role");
  const calls: (string | null)[] = [];
  render(<Harness calls={calls} tasks={[OTHER, { ...TARGET, role: "review" }, ENDED]} />);
  const role = await screen.findByRole("radio", { name: "Role", checked: true });
  const list = within(screen.getByRole("region", { name: "Task groups" }));
  expect(list.getByRole("heading", { name: /review/ })).toBeTruthy();
  expect(list.getByRole("heading", { name: /No role/ })).toBeTruthy();
  fireEvent.keyDown(role, { key: "ArrowLeft" });
  expect(document.activeElement).toBe(list.getByRole("radio", { name: "Worker", checked: true }));
  expect(window.location.search).toContain("group=worker");
  const target = list.getByRole("button", { name: /Filtered target/ });
  fireEvent.keyDown(target, { key: "ArrowDown" });
  expect(document.activeElement).toBe(list.getByRole("button", { name: /Other visible/ }));
  target.focus();
  fireEvent.click(target);
  const bench = await screen.findByRole("dialog", { name: "Task workbench" });
  fireEvent.keyDown(bench, { key: "j" });
  expect(calls).toEqual([TARGET.id, OTHER.id]);
  fireEvent.click(within(bench).getByRole("button", { name: "Back to List" }));
  await waitFor(() => expect(document.activeElement).toBe(target));
  expect(screen.queryByRole("dialog")).toBeNull();
  fireEvent.keyDown(document, { key: "1" });
  expect(window.location.search).not.toContain("group=");
  fireEvent.keyDown(document, { key: "2" });
  expect(screen.getByRole("radio", { name: "Worker", checked: true })).toBeTruthy();
  expect(window.localStorage.getItem("myrlet.lastView")).toBe("list");
  expect(window.localStorage.getItem("myrlet.lastGroup")).toBe("worker");
});

it("keeps Worker approval distinct from Admin access in settings links", async () => {
  const client = new HubClient({ baseUrl: "" });
  window.history.replaceState(null, "", "/?panel=settings&section=workerApproval");
  render(<Harness calls={[]} client={client} />);
  const panel = await screen.findByRole("dialog", { name: "Worker Approval Policy" });
  expect(within(panel).getByRole("button", { name: "Automatic approval" })).toBeTruthy();
  expect(window.location.search).toContain("section=workerApproval");
});

it("keeps a live task reachable when it moves between status groups and restores saved grouping", async () => {
  window.localStorage.setItem("myrlet.lastView", "list");
  window.localStorage.setItem("myrlet.lastGroup", "role");
  const view = render(<Harness calls={[]} tasks={[TARGET, OTHER]} />);
  expect(await screen.findByRole("radio", { name: "Role", checked: true })).toBeTruthy();
  fireEvent.click(screen.getByRole("radio", { name: "Status" }));
  const list = within(screen.getByRole("region", { name: "Task groups" }));
  const target = list.getByRole("button", { name: /Filtered target — Running/ });
  expect(target.dataset.salience).toBe("live");
  target.focus();
  view.rerender(<Harness calls={[]} tasks={[{ ...TARGET, status: "idle" }, OTHER]} />);
  expect(list.getByRole("button", { name: /Filtered target — Idle/ })).toBe(target);
  expect(target.dataset.salience).toBe("waiting");
  expect(document.activeElement).toBe(target);
  expect(target.querySelector(".grouped-active")?.textContent).toBe("—");
  act(() => {
    window.history.pushState(null, "", "/?view=list&group=invalid");
    window.dispatchEvent(new PopStateEvent("popstate"));
  });
  expect(window.location.search).toBe("?view=list&group=status");
});

it("follows a visible keyboard row across status groups but respects scrolling away", async () => {
  window.history.replaceState(null, "", "/?view=list&group=status");
  const tasks = [TARGET, OTHER];
  const view = render(<Harness calls={[]} tasks={tasks} />);
  const row = await screen.findByRole("button", { name: /Filtered target — Running/ });
  const port = row.parentElement!;
  Object.defineProperty(port, "clientHeight", { value: 200 });
  Object.defineProperty(port.querySelector(".grouped-columns"), "offsetHeight", { value: 28 });
  Object.defineProperty(row, "offsetHeight", { value: 36 });
  Object.defineProperty(row, "offsetTop", { get: () => row.dataset.status === "running" ? 60 : 600 });
  row.scrollIntoView = vi.fn();
  row.focus();
  const settled = [{ ...TARGET, status: "finished" as const }, OTHER];
  view.rerender(<Harness calls={[]} tasks={settled} />);
  expect(row.scrollIntoView).toHaveBeenCalledWith({ block: "nearest" });
  port.scrollTop = 580; // The previous row starts underneath the sticky columns.
  view.rerender(<Harness calls={[]} tasks={tasks} />);
  expect(row.scrollIntoView).toHaveBeenCalledTimes(1);
});
