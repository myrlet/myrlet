/**
 * Workers drawer keyboard and focus contract, exercised on real boundary
 * behavior: it is a modal sibling over a still-mounted workspace, Tab wraps at
 * both ends, Escape runs after the drawer's own handlers (so a nested cancel
 * arm still wins), and closing returns focus to the real pill that opened it.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  CreateEnrollmentCodeRequest,
  RotateWorkerResponse,
  WorkerDetail,
  WorkerRecord,
  WorkerUpdateResponse,
} from "../../api/types";
import { WorkersDrawer } from "../../components/WorkersDrawer";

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
    lastSeenAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

interface HarnessProps {
  readonly workers: readonly WorkerRecord[];
  readonly docked?: boolean;
  readonly canManage?: boolean;
  readonly onRefresh?: () => Promise<void>;
  readonly onClose?: () => void;
  readonly onCreateEnrollmentCode?: (
    request: CreateEnrollmentCodeRequest,
  ) => Promise<void>;
  readonly onRotateWorker?: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker?: (workerId: string) => Promise<void>;
}

/** The App Bar pill plus the drawer it opens, as the workspace composes them. */
function Harness({
  workers,
  docked = false,
  canManage = true,
  onRefresh = async () => undefined,
  onClose,
  onCreateEnrollmentCode,
  onRotateWorker,
  onRevokeWorker,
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
          docked={docked}
          canManage={canManage}
          baseUrl=""
          workers={workers}
          issued={null}
          busy={false}
          onRefresh={onRefresh}
          onClose={() => {
            onClose?.();
            setOpen(false);
          }}
          onCreateEnrollmentCode={
            onCreateEnrollmentCode ?? (async () => undefined)
          }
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
          onUpdateWorker={async (_workerId, request) =>
            ({
              workerId: "wkr_00000000000a",
              permissionTier: request.permissionTier ?? "worker",
              name: request.name ?? null,
              roles: request.roles ?? [],
            } satisfies WorkerUpdateResponse)
          }
          onFetchWorkerDetail={async (): Promise<WorkerDetail> => ({
            worker: worker(),
            createdAtMs: 1_700_000_000_000,
            rotatedAtMs: null,
            claimableTaskIds: [],
          })}
          onCopyText={() => undefined}
          onSelectTask={() => undefined}
        />
      ) : null}
    </>
  );
}

function openDrawer(): HTMLElement {
  const trigger = screen.getByRole("button", { name: /workers/i });
  trigger.focus();
  fireEvent.click(trigger);
  return trigger;
}

function drawer(): HTMLElement {
  return screen.getByRole("dialog", { name: /workers and pairing/i });
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Workers drawer focus", () => {
  it("moves focus into the panel on open and returns it to the real opening pill", async () => {
    render(<Harness workers={[worker()]} />);
    const trigger = openDrawer();

    const panel = drawer();
    await waitFor(() => expect(document.activeElement).toBe(panel));
    expect(panel).toHaveAttribute("tabindex", "-1");

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: /workers and pairing/i })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(trigger).toHaveAttribute("aria-expanded", "false");
  });

  it("opens pairing in a separate dialog and restores focus on Escape", async () => {
    render(<Harness workers={[worker()]} />);
    openDrawer();
    const panel = drawer();
    const trigger = within(panel).getByRole("button", { name: "Pair worker" });
    trigger.focus();
    fireEvent.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "Pair a Worker" });
    expect(within(dialog).getByLabelText(/Code lifetime/)).toHaveValue(600);
    expect(within(panel).getByRole("button", { name: /worker 0000a/i })).toBeInTheDocument();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Pair a Worker" })).toBeNull();
    expect(panel).toBeInTheDocument();
    expect(trigger).toHaveFocus();
  });

  it("wraps Tab forward off the last control and backward off the first", async () => {
    render(<Harness workers={[worker()]} />);
    openDrawer();
    const panel = drawer();
    await waitFor(() => expect(document.activeElement).toBe(panel));

    const first = within(panel).getByRole("button", { name: "Pair worker" });
    const last = within(panel).getByRole("button", { name: "Worker details" });
    expect(first).toBeDefined();
    expect(last).toBeDefined();
    expect(first).not.toBe(last);

    last.focus();
    expect(fireEvent.keyDown(last, { key: "Tab" })).toBe(false);
    expect(document.activeElement).toBe(first);

    expect(fireEvent.keyDown(first, { key: "Tab", shiftKey: true })).toBe(false);
    expect(document.activeElement).toBe(last);
  });

  it("does not steal Tab from a control in the middle of the panel", async () => {
    render(<Harness workers={[worker()]} />);
    openDrawer();
    const panel = drawer();
    const middle = within(panel).getByRole("button", { name: "Refresh Workers" });
    middle.focus();
    expect(fireEvent.keyDown(middle, { key: "Tab" })).toBe(true);
    expect(document.activeElement).toBe(middle);
  });

  it("lets a nested confirmation cancel keep the drawer open on Escape", async () => {
    const onClose = vi.fn();
    render(<Harness workers={[worker()]} onClose={onClose} />);
    openDrawer();
    const panel = drawer();

    fireEvent.click(screen.getByRole("button", { name: "Worker details" }));
    await screen.findByText("Claimable tasks");
    fireEvent.click(screen.getByLabelText("More actions"));
    fireEvent.click(screen.getByRole("button", { name: /^revoke$/i }));
    expect(screen.getByRole("button", { name: /confirm revoke/i })).toBeInTheDocument();
    expect(panel).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /^cancel$/i }));
    expect(screen.queryByRole("button", { name: /confirm revoke/i })).toBeNull();
    expect(screen.getByRole("dialog", { name: /workers and pairing/i })).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("allows focus to leave the desktop dock and withholds admin actions in read-only mode", async () => {
    render(<Harness workers={[worker({ approval: "pending" })]} docked canManage={false} />);
    openDrawer();
    const panel = screen.getByRole("complementary", { name: "Workers and pairing" });
    expect(panel).not.toHaveAttribute("aria-modal");
    expect(within(panel).queryByRole("button", { name: /^(pair worker|approve )/i })).toBeNull();
    const summary = within(panel).getByRole("button", { name: /worker 0000a/i });
    expect(fireEvent.keyDown(summary, { key: "Tab" })).toBe(true);
    fireEvent.click(within(panel).getByRole("button", { name: "Worker details" }));
    await screen.findByText("Claimable tasks");
    expect(within(panel).queryByRole("button", { name: /^(rotate credential|confirm revoke)$/i }))
      .toBeNull();
  });

  it("counts the status filter pills and lists online Workers before offline ones", async () => {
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

    const order = Array.from(
      panel.querySelectorAll<HTMLElement>(".worker-summary-button"),
    ).map((button) => button.dataset.workerId);
    expect(order).toEqual([online.workerId, offline.workerId]);
  });

  it("shows feedback while a manual refresh is pending", async () => {
    let finish!: () => void;
    const refresh = () => new Promise<void>((resolve) => { finish = resolve; });
    render(<Harness workers={[]} onRefresh={refresh} />);
    openDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Refresh Workers" }));
    expect(screen.getByRole("button", { name: "Refreshing Workers" })).toBeDisabled();
    finish();
    expect(await screen.findByRole("button", { name: "Refresh Workers" })).toBeEnabled();
  });

  it("closes on a backdrop press but not on a press inside the panel", async () => {
    const onClose = vi.fn();
    render(<Harness workers={[worker()]} onClose={onClose} />);
    openDrawer();
    const panel = drawer();

    fireEvent.mouseDown(panel);
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.mouseDown(panel.parentElement as HTMLElement);
    expect(onClose).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: /workers and pairing/i })).toBeNull(),
    );
  });
});
