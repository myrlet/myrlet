/**
 * Workers overlay: modal focus containment, the pairing dialog and its in-place
 * validation, Worker attribute editing, destructive-action confirmation, and
 * read-only behavior when Admin authority is not confirmed.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  SnapshotTaskSummary,
  WorkerRecord,
  WorkerUpdateResponse,
} from "../api/types";
import { makeWorker, workerDetail } from "../test/fixtures";
import { WorkersDrawer } from "./WorkersDrawer";
import type { WorkersDrawerProps } from "./WorkersDrawer";

function worker(overrides: Partial<WorkerRecord> = {}): WorkerRecord {
  return makeWorker("wkr_00000000000a", {
    name: "Alpha",
    roles: [],
    inventory: { slots: 2, capabilities: ["docker"], executors: [{ kind: "claude", models: [] }] },
    ...overrides,
  });
}

type UpdateHandler = NonNullable<WorkersDrawerProps["onUpdateWorker"]>;

interface HarnessProps {
  readonly workers: readonly WorkerRecord[];
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly canManage?: boolean;
  readonly onClose?: () => void;
  readonly onFocusWorker?: (workerId: string) => void;
  readonly onSelectTask?: (taskId: string) => void;
  readonly onUpdateWorker?: UpdateHandler;
  readonly onRotateWorker?: WorkersDrawerProps["onRotateWorker"];
  readonly onRevokeWorker?: WorkersDrawerProps["onRevokeWorker"];
  readonly onCopyText?: (label: string, text: string) => void;
}

/** The App Bar trigger plus the overlay it opens, as the workspace composes them. */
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
  // Mirrors the workspace Escape priority: the topmost overlay closes first.
  useEffect(() => {
    if (!open) return;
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
          onClose={() => {
            onClose?.();
            setOpen(false);
          }}
          onCreateEnrollmentCode={async () => undefined}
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
            (async (workerId, request) =>
              ({
                workerId,
                permissionTier: request.permissionTier ?? "worker",
                name: request.name ?? null,
                roles: request.roles ?? [],
              }) satisfies WorkerUpdateResponse)
          }
          onFetchWorkerDetail={async (workerId) => workerDetail(worker({ workerId }))}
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

describe("Workers overlay focus management", () => {
  it("renders as a modal and returns focus to the opener on Escape", async () => {
    render(<Harness workers={[worker()]} />);
    const trigger = openDrawer();
    const panel = drawer();
    await waitFor(() => expect(document.activeElement).toBe(panel));
    expect(panel).toHaveAttribute("aria-modal", "true");
    expect(panel.parentElement).toHaveClass("workers-backdrop");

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
});

describe("Workers pairing validation", () => {
  it("validates the lifetime inline and returns focus to the pairing trigger", async () => {
    render(<Harness workers={[worker()]} />);
    openDrawer();
    const panel = drawer();
    const openPairing = within(panel).getByRole("button", { name: /^Pair worker$/i });
    openPairing.focus();
    fireEvent.click(openPairing);

    const dialog = await screen.findByRole("dialog", { name: "Pair a Worker" });
    expect(within(dialog).getByLabelText(/Code lifetime/)).toHaveValue(600);

    fireEvent.change(within(dialog).getByLabelText(/Code lifetime/), {
      target: { value: "0" },
    });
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

describe("Workers administration", () => {
  it("edits roles and the permission tier through the in-place form", async () => {
    const onUpdateWorker = vi.fn(
      async (workerId: string, request: Parameters<UpdateHandler>[1]): Promise<WorkerUpdateResponse> => ({
        workerId,
        permissionTier: request.permissionTier ?? "worker",
        name: request.name ?? null,
        roles: request.roles ?? [],
      }),
    );
    render(
      <Harness
        workers={[worker({ workerId: "w1", name: null, roles: ["coding"] })]}
        onUpdateWorker={onUpdateWorker}
      />,
    );
    openDrawer();
    fireEvent.click(within(drawer()).getByRole("option"));
    await waitFor(() => expect(screen.getByRole("article", { name: /details$/i })).toBeTruthy());
    fireEvent.click(within(detail()).getByRole("button", { name: /^Edit$/i }));

    const form = within(detail()).getByRole("form", { name: /Edit attributes/i });
    expect(within(form).getByText("coding")).toBeInTheDocument();
    fireEvent.click(within(form).getByRole("button", { name: "Remove role coding" }));

    const roleInput = within(form).getByLabelText(/Add role/i);
    fireEvent.change(roleInput, { target: { value: "build" } });
    fireEvent.keyDown(roleInput, { key: "Enter" });
    fireEvent.change(roleInput, { target: { value: "deploy" } });
    fireEvent.keyDown(roleInput, { key: "Enter" });
    fireEvent.change(roleInput, { target: { value: "" } });
    fireEvent.keyDown(roleInput, { key: "Backspace" });
    expect(within(form).queryByText("deploy")).toBeNull();
    expect(within(form).getByText("build")).toBeInTheDocument();

    fireEvent.click(within(form).getByRole("button", { name: /^Owner$/i }));
    fireEvent.click(within(form).getByRole("button", { name: /^Save$/i }));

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
        workers={[worker({ workerId: "w1", name: "Alpha" })]}
        onRotateWorker={onRotateWorker}
        onRevokeWorker={onRevokeWorker}
      />,
    );
    openDrawer();
    const panel = drawer();
    fireEvent.click(within(panel).getByRole("option"));
    await waitFor(() => expect(detail()).toBeTruthy());

    fireEvent.click(within(detail()).getByLabelText("More actions"));
    fireEvent.click(within(detail()).getByRole("button", { name: /Rotate credential/i }));
    expect(onRotateWorker).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Confirm rotate" }));
    await waitFor(() => expect(onRotateWorker).toHaveBeenCalledWith("w1"));
    expect(within(detail()).getByText("New credential (shown once)")).toBeInTheDocument();
    expect(within(detail()).getByText("cred-once")).toBeInTheDocument();

    fireEvent.click(within(detail()).getByLabelText("More actions"));
    fireEvent.click(within(detail()).getByRole("button", { name: /^Revoke$/i }));
    expect(within(panel).getByRole("alert")).toHaveTextContent(/cannot be undone/i);
    expect(onRevokeWorker).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Confirm revoke" }));
    await waitFor(() => expect(onRevokeWorker).toHaveBeenCalledWith("w1"));
  });

  it("withholds administrative actions in read-only mode", async () => {
    render(<Harness workers={[worker()]} canManage={false} />);
    openDrawer();
    const panel = drawer();
    fireEvent.click(within(panel).getByRole("option"));
    await waitFor(() => expect(detail()).toBeTruthy());

    expect(within(panel).queryByRole("button", { name: /^Pair worker$/i })).toBeNull();
    expect(within(detail()).queryByRole("button", { name: /^Edit$/i })).toBeNull();
    expect(within(detail()).queryByLabelText("More actions")).toBeNull();
  });
});

describe("Workers fleet capacity and ordering", () => {
  it("reports capacity, counted filters, and online-first order", async () => {
    const online = worker({
      workerId: "wz",
      name: "Zulu",
      activeTasks: 1,
      inventory: { slots: 2, capabilities: [], executors: [{ kind: "claude", models: [] }] },
    });
    const offline = worker({
      workerId: "wa",
      name: "Alpha",
      online: false,
      inventory: { slots: 4, capabilities: [], executors: [{ kind: "claude", models: [] }] },
    });
    const pending = worker({
      workerId: "wp",
      name: "Pending",
      approval: "pending",
      inventory: { slots: 2, capabilities: [], executors: [{ kind: "claude", models: [] }] },
    });

    render(<Harness workers={[offline, online, pending]} />);
    openDrawer();
    const panel = drawer();

    const telemetry = within(panel).getByLabelText("Worker telemetry");
    expect(telemetry).toHaveTextContent("1 online · 1/2 free");
    // The pending Worker is counted only under Pending, not also as offline.
    expect(within(panel).getByText(/1 offline · 4 slots last reported/)).toBeInTheDocument();
    expect(within(panel).getByText("1 Pending")).toBeInTheDocument();

    const filters = within(panel).getByRole("group", { name: "Filter Workers by status" });
    expect(within(filters).getByRole("button", { name: /^Online 1$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^Offline 1$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^Pending 1$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^Revoked 0$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^All 3$/ })).toBeInTheDocument();

    const order = Array.from(panel.querySelectorAll<HTMLElement>(".worker-overview-row")).map(
      (row) => row.dataset.workerId,
    );
    expect(order).toEqual(["wz", "wp", "wa"]);
  });
});
