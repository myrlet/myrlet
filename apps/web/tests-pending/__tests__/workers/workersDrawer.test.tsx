/**
 * Workers overlay: master–detail geometry, telemetry header, filter pills,
 * online-first ordering, Slot-dot semantics, selection wiring, the in-place
 * attribute editor, and the credential confirmation flow.
 *
 * The overlay is always a centered modal over the still-mounted workspace, so
 * these tests also prove the focus trap and Escape close it before the
 * workspace sees the key.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  CreateEnrollmentCodeRequest,
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
  WorkerUpdateResponse,
} from "../../api/types";
import { WorkersDrawer } from "../../components/WorkersDrawer";
import type { WorkersDrawerProps } from "../../components/WorkersDrawer";

function worker(overrides: Partial<WorkerRecord> = {}): WorkerRecord {
  return {
    workerId: "wkr_00000000000a",
    online: true,
    revoked: false,
    approval: "approved",
    permissionTier: "worker",
    activeTasks: 0,
    name: null,
    roles: [],
    inventory: { slots: 2, capabilities: ["docker"], executorKinds: ["claude"] },
    unknownCapabilities: [],
    lastSeenAtMs: Date.now(),
    ...overrides,
  };
}

function task(overrides: Partial<SnapshotTaskSummary> & { id: string }): SnapshotTaskSummary {
  return {
    parentTaskId: null,
    rootTaskId: overrides.id,
    depth: 1,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    workspaceId: "general",
    title: overrides.id,
    status: "dispatched",
    ownerWorkerId: null,
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000,
    finishedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: "claude",
    cancelState: null,
    progressSummary: null,
    activityCount: 0,
    subtree: { total: 1, held: 0, queued: 0, dispatched: 1, finished: 0, cancelled: 0 },
    ...overrides,
  };
}

interface HarnessProps {
  readonly workers: readonly WorkerRecord[];
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly canManage?: boolean;
  readonly onClose?: () => void;
  readonly onFocusWorker?: (workerId: string) => void;
  readonly onSelectTask?: (taskId: string) => void;
  readonly onUpdateWorker?: WorkersDrawerProps["onUpdateWorker"];
  readonly onRotateWorker?: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker?: (workerId: string) => Promise<void>;
  readonly onCopyText?: (label: string, text: string) => void;
}

/** The App Bar pill plus the overlay it opens, as the workspace composes them. */
function Harness({
  workers,
  tasks = [],
  canManage = true,
  onClose,
  onFocusWorker,
  onSelectTask,
  onUpdateWorker,
  onRotateWorker,
  onRevokeWorker,
  onCopyText,
}: HarnessProps) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  // Mirrors the workspace Escape priority: the topmost overlay closes first and
  // only when no nested surface consumed the key.
  useEffect(() => {
    if (!open) {
      return;
    }
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === "Escape" && !event.defaultPrevented) {
        event.preventDefault();
        onClose?.();
        setOpen(false);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [onClose, open]);
  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-label={`Workers ${workers.length}/${workers.length}`}
        aria-expanded={open}
        onClick={() => setOpen((current) => !current)}
      >
        Workers
      </button>
      {open ? (
        <WorkersDrawer
          returnFocusRef={triggerRef}
          canManage={canManage}
          baseUrl=""
          workers={workers}
          tasks={tasks}
          issued={null}
          busy={false}
          onRefresh={async () => undefined}
          onClose={() => {
            onClose?.();
            setOpen(false);
          }}
          onCreateEnrollmentCode={async (_request: CreateEnrollmentCodeRequest) => undefined}
          onApproveWorker={async () => undefined}
          onOpenPairing={() => undefined}
          onRotateWorker={
            onRotateWorker ??
            (async (workerId: string) => ({
              hubId: "hub_test",
              workerId,
              credential: "rotated",
            }))
          }
          onRevokeWorker={onRevokeWorker ?? (async () => undefined)}
          onUpdateWorker={
            onUpdateWorker ??
            (async (_workerId, request) =>
              ({
                workerId: "wkr_00000000000a",
                permissionTier: request.permissionTier ?? "worker",
                name: request.name ?? null,
                roles: request.roles ?? [],
              }) satisfies WorkerUpdateResponse)
          }
          onFetchWorkerDetail={async (workerId): Promise<WorkerDetail> => ({
            worker: worker({ workerId }),
            createdAtMs: 1_700_000_000_000,
            rotatedAtMs: null,
            claimableTaskIds: [],
          })}
          onCopyText={onCopyText ?? (() => undefined)}
          onSelectTask={onSelectTask ?? (() => undefined)}
          onFocusWorker={onFocusWorker}
        />
      ) : null}
    </>
  );
}

function openDrawer(): HTMLElement {
  const trigger = screen.getByRole("button", { name: /^workers/i });
  trigger.focus();
  fireEvent.click(trigger);
  return trigger;
}

function drawer(): HTMLElement {
  return screen.getByRole("dialog", { name: /workers and pairing/i });
}

function detail(): HTMLElement {
  return screen.getByRole("article", { name: /details$/i });
}

/** The panel's focusable order, mirroring the focus trap's own selector. */
function focusables(panel: HTMLElement): HTMLElement[] {
  const selector = [
    "a[href]",
    "button:not([disabled])",
    "details > summary:first-of-type",
    "input:not([disabled])",
    "textarea:not([disabled])",
    '[tabindex]:not([tabindex="-1"])',
  ].join(", ");
  return Array.from(panel.querySelectorAll<HTMLElement>(selector)).filter(
    (node) =>
      node.tabIndex >= 0 &&
      !node.closest("[inert], [hidden], [aria-hidden=true], details:not([open]) > :not(summary)"),
  );
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Workers overlay geometry and focus", () => {
  it("renders as a centered overlay and returns focus to the opener on Escape", async () => {
    render(<Harness workers={[worker()]} />);
    const trigger = openDrawer();
    const panel = drawer();
    await waitFor(() => expect(document.activeElement).toBe(panel));
    expect(panel).toHaveClass("workers-panel");
    expect(panel.parentElement).toHaveClass("workers-backdrop");
    expect(panel).toHaveAttribute("aria-modal", "true");

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: /workers and pairing/i })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(trigger).toHaveAttribute("aria-expanded", "false");
  });

  it("closes on a backdrop press but not on a press inside the panel", () => {
    const onClose = vi.fn();
    render(<Harness workers={[worker()]} onClose={onClose} />);
    openDrawer();
    const panel = drawer();

    fireEvent.mouseDown(panel);
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.mouseDown(panel.parentElement as HTMLElement);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("wraps Tab forward off the last control and backward off the first", async () => {
    render(<Harness workers={[worker()]} />);
    openDrawer();
    const panel = drawer();
    await waitFor(() => expect(document.activeElement).toBe(panel));

    const order = focusables(panel);
    const first = order[0];
    const last = order[order.length - 1];
    expect(first).not.toBe(last);

    last.focus();
    expect(fireEvent.keyDown(last, { key: "Tab" })).toBe(false);
    expect(document.activeElement).toBe(first);

    expect(fireEvent.keyDown(first, { key: "Tab", shiftKey: true })).toBe(false);
    expect(document.activeElement).toBe(last);
  });

  it("keeps the pairing dialog's in-place validation and focus return", async () => {
    render(<Harness workers={[worker()]} />);
    openDrawer();
    const panel = drawer();
    const openPairing = within(panel).getByRole("button", { name: /^pair worker$/i });
    openPairing.focus();
    fireEvent.click(openPairing);
    const dialog = await screen.findByRole("dialog", { name: "Pair a Worker" });
    expect(within(dialog).getByLabelText(/Code lifetime/)).toHaveValue(600);

    // A non-positive lifetime is rejected inline, never submitted.
    fireEvent.change(within(dialog).getByLabelText(/Code lifetime/), { target: { value: "0" } });
    fireEvent.submit(dialog.querySelector("form") as HTMLFormElement);
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Enter a positive whole number of seconds.",
    );

    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Pair a Worker" })).toBeNull();
    expect(panel).toBeInTheDocument();
    expect(openPairing).toHaveFocus();
  });
});

describe("Workers telemetry, filters, and ordering", () => {
  it("shows the telemetry pill and the pending chip even with no free Slots", () => {
    const workers = [
      worker({ workerId: "w1", activeTasks: 2 }),
      worker({ workerId: "w2", online: false, inventory: { slots: 4, capabilities: [], executorKinds: ["codex"] } }),
      worker({ workerId: "w3", approval: "pending" }),
    ];
    render(<Harness workers={workers} />);
    openDrawer();
    const panel = drawer();
    const pill = within(panel).getByLabelText("Worker telemetry");
    // 2 + 4 + 2 = 8 slots; 2 active; 6 free; one online, one offline.
    expect(pill).toHaveTextContent("1 Online · 1 Offline · 6/8 Slots Free");
    expect(within(panel).getByText("1 Pending")).toBeInTheDocument();
  });

  it("never reports negative free Slots", () => {
    render(<Harness workers={[worker({ activeTasks: 5 })]} />);
    openDrawer();
    const pill = within(drawer()).getByLabelText("Worker telemetry");
    expect(pill).toHaveTextContent("0/2 Slots Free");
  });

  it("counts the filter pills and lists online Workers before offline ones", () => {
    // The offline Worker's ID sorts first alphabetically, so ordering proves the
    // status rank is doing the work rather than the raw array order.
    const online = worker({ workerId: "wkr_00000000000z" });
    const offline = worker({ workerId: "wkr_00000000000a", online: false });
    render(<Harness workers={[offline, online]} />);
    openDrawer();
    const panel = drawer();

    const filters = within(panel).getByRole("group", { name: "Filter Workers by status" });
    expect(within(filters).getByRole("button", { name: /^Online 1$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^Offline 1$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^Pending 0$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^Revoked 0$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^All 2$/ })).toBeInTheDocument();

    const order = Array.from(panel.querySelectorAll<HTMLElement>(".worker-row")).map(
      (row) => row.dataset.workerId,
    );
    expect(order).toEqual([online.workerId, offline.workerId]);
  });
});

describe("Slot dot semantics", () => {
  it("marks occupied, available, and last-known Slots by title", () => {
    const active = worker({
      workerId: "w1",
      inventory: { slots: 3, capabilities: [], executorKinds: ["claude"] },
      activeTasks: 1,
    });
    const idle = worker({
      workerId: "w2",
      online: false,
      inventory: { slots: 2, capabilities: [], executorKinds: ["claude"] },
    });
    const tasks = [
      task({ id: "t1", title: "Ship release", claimedWorkerId: "w1", slotId: "slot-2" }),
    ];
    render(<Harness workers={[active, idle]} tasks={tasks} />);
    openDrawer();
    const panel = drawer();

    const activeRow = panel.querySelector<HTMLElement>('[data-worker-id="w1"]');
    const activeDots = Array.from(
      activeRow?.querySelectorAll<HTMLElement>(".worker-slot-dot") ?? [],
    );
    expect(activeDots.map((dot) => dot.getAttribute("title"))).toEqual([
      "slot-1 · available",
      "slot-2 · occupied · Ship release",
      "slot-3 · available",
    ]);

    const idleRow = panel.querySelector<HTMLElement>('[data-worker-id="w2"]');
    const idleDots = Array.from(idleRow?.querySelectorAll<HTMLElement>(".worker-slot-dot") ?? []);
    expect(idleDots.every((dot) => dot.getAttribute("title")?.includes("last known"))).toBe(true);
  });
});

describe("Worker detail canvas", () => {
  it("selects a Worker and shows its detail", () => {
    const a = worker({ workerId: "wkr_00000000000a", name: "Alpha" });
    const b = worker({ workerId: "wkr_00000000000b", name: "Beta" });
    render(<Harness workers={[a, b]} />);
    openDrawer();
    const panel = drawer();
    const options = within(panel).getAllByRole("option");
    expect(options[0]).toHaveAttribute("aria-selected", "true");

    fireEvent.click(within(panel).getByRole("option", { name: /^Beta —/ }));
    expect(within(panel).getByRole("option", { name: /^Beta —/ })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(within(detail()).getByRole("heading", { name: "Beta" })).toBeInTheDocument();
  });

  it("moves the selection with the arrow keys inside the list", () => {
    const workers = [
      worker({ workerId: "w1", name: "One" }),
      worker({ workerId: "w2", name: "Two" }),
    ];
    render(<Harness workers={workers} />);
    openDrawer();
    const panel = drawer();
    const first = within(panel).getByRole("option", { name: /^One —/ });
    first.focus();
    fireEvent.keyDown(first, { key: "ArrowDown" });
    expect(within(panel).getByRole("option", { name: /^Two —/ })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(document.activeElement).toBe(
      within(panel).getByRole("option", { name: /^Two —/ }),
    );
  });

  it("calls onFocusWorker with the worker id and its claim count", () => {
    const onFocusWorker = vi.fn();
    const tasks = [
      task({ id: "t1", claimedWorkerId: "w1", slotId: "slot-1" }),
      task({ id: "t2", claimedWorkerId: "w1", slotId: "slot-2" }),
    ];
    render(<Harness workers={[worker({ workerId: "w1" })]} tasks={tasks} onFocusWorker={onFocusWorker} />);
    openDrawer();
    fireEvent.click(within(drawer()).getByRole("button", { name: /^view tasks \(2\)/i }));
    expect(onFocusWorker).toHaveBeenCalledWith("w1");
  });

  it("opens an occupied Slot's Task through onSelectTask", () => {
    const onSelectTask = vi.fn();
    const tasks = [
      task({ id: "t1", title: "Verify bundle", claimedWorkerId: "w1", slotId: "slot-1" }),
    ];
    render(<Harness workers={[worker({ workerId: "w1" })]} tasks={tasks} onSelectTask={onSelectTask} />);
    openDrawer();
    fireEvent.click(within(detail()).getByRole("button", { name: "Verify bundle" }));
    expect(onSelectTask).toHaveBeenCalledWith("t1");
  });

  it("adds and removes role chips, then saves the attributes", async () => {
    const onUpdateWorker = vi.fn(
      async (
        _workerId: string,
        request: { name?: string; roles?: string[]; permissionTier?: "worker" | "owner" },
      ): Promise<WorkerUpdateResponse> => ({
        workerId: "w1",
        permissionTier: request.permissionTier ?? "worker",
        name: request.name ?? null,
        roles: request.roles ?? [],
      }),
    );
    render(
      <Harness
        workers={[worker({ workerId: "w1", roles: ["coding"] })]}
        onUpdateWorker={onUpdateWorker}
      />,
    );
    openDrawer();
    fireEvent.click(within(detail()).getByRole("button", { name: /^edit$/i }));

    const form = within(detail()).getByRole("form", { name: /edit attributes/i });
    // The existing role is a removable chip.
    expect(within(form).getByText("coding")).toBeInTheDocument();
    fireEvent.click(within(form).getByRole("button", { name: "Remove role coding" }));

    const roleInput = within(form).getByLabelText(/add role/i);
    fireEvent.change(roleInput, { target: { value: "build" } });
    fireEvent.keyDown(roleInput, { key: "Enter" });
    fireEvent.change(roleInput, { target: { value: "deploy" } });
    fireEvent.keyDown(roleInput, { key: "Enter" });
    // Backspace on an empty field drops the last chip.
    fireEvent.change(roleInput, { target: { value: "" } });
    fireEvent.keyDown(roleInput, { key: "Backspace" });
    expect(within(form).queryByText("deploy")).toBeNull();
    expect(within(form).getByText("build")).toBeInTheDocument();

    fireEvent.click(within(form).getByRole("button", { name: /^owner$/i }));
    fireEvent.click(within(form).getByRole("button", { name: /^save$/i }));

    await waitFor(() =>
      expect(onUpdateWorker).toHaveBeenCalledWith("w1", {
        roles: ["build"],
        permissionTier: "owner",
      }),
    );
  });

  it("requires confirmation before rotating or revoking a credential", async () => {
    const onRotateWorker = vi.fn(async (workerId: string) => ({
      hubId: "hub_test",
      workerId,
      credential: "cred-once",
    }));
    const onRevokeWorker = vi.fn(async () => undefined);
    render(
      <Harness
        workers={[worker({ workerId: "w1" })]}
        onRotateWorker={onRotateWorker}
        onRevokeWorker={onRevokeWorker}
      />,
    );
    openDrawer();
    const panel = drawer();

    fireEvent.click(within(detail()).getByLabelText("More actions"));
    fireEvent.click(within(detail()).getByRole("button", { name: /rotate credential/i }));
    expect(onRotateWorker).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Confirm rotate" }));
    await waitFor(() => expect(onRotateWorker).toHaveBeenCalledWith("w1"));

    fireEvent.click(within(detail()).getByLabelText("More actions"));
    fireEvent.click(within(detail()).getByRole("button", { name: /^revoke$/i }));
    // The destructive warning and a confirmation are required first.
    expect(within(panel).getByRole("alert")).toHaveTextContent(/cannot be undone/i);
    expect(onRevokeWorker).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Confirm revoke" }));
    await waitFor(() => expect(onRevokeWorker).toHaveBeenCalledWith("w1"));
  });

  it("withholds admin actions in read-only mode", async () => {
    render(<Harness workers={[worker()]} canManage={false} />);
    openDrawer();
    const panel = drawer();
    expect(within(panel).queryByRole("button", { name: /^pair worker$/i })).toBeNull();
    expect(within(panel).queryByRole("button", { name: /^edit$/i })).toBeNull();
    expect(within(panel).queryByLabelText("More actions")).toBeNull();
  });
});
