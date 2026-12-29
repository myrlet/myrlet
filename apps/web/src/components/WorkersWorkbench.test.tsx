import { useWorkspaceStore } from "../state/useWorkspaceStore";
/**
 * Workers overlay: modal focus containment, the pairing dialog and its in-place
 * validation, Worker attribute editing, destructive-action confirmation, and
 * read-only behavior when Admin authority is not confirmed.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SnapshotTaskSummary, WorkerRecord, WorkerUpdateResponse } from "../api/types";
import { makeWorker, workerDetail } from "../test/fixtures";
import { WorkersWorkbench } from "./WorkersWorkbench";
import type { WorkersWorkbenchProps } from "./WorkersWorkbench";

function worker(overrides: Partial<WorkerRecord> = {}): WorkerRecord {
  return makeWorker("4834S1C6DSYZ6BDA", {
    name: "Alpha",
    inventory: { slots: 2, capabilities: ["docker"], executors: [{ kind: "claude", models: [] }] },
    ...overrides,
  });
}

type UpdateHandler = NonNullable<WorkersWorkbenchProps["onUpdateWorker"]>;

interface HarnessProps {
  readonly workers: readonly WorkerRecord[];
  readonly tasks?: readonly SnapshotTaskSummary[];
  readonly canManage?: boolean;
  readonly onClose?: () => void;
  readonly onFocusWorker?: (workerId: string) => void;
  readonly onSelectTask?: (taskId: string) => void;
  readonly onUpdateWorker?: UpdateHandler;
  readonly onRotateWorker?: WorkersWorkbenchProps["onRotateWorker"];
  readonly onRevokeWorker?: WorkersWorkbenchProps["onRevokeWorker"];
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
        <WorkersWorkbench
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
          onRotateWorker={
            onRotateWorker ??
            (async (workerId: string) => ({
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
                draining: request.draining ?? false,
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

function openWorkbench(): HTMLElement {
  const trigger = screen.getByRole("button", { name: /^workers/i });
  trigger.focus();
  fireEvent.click(trigger);
  return trigger;
}

function workbench(): HTMLElement {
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
      node.tabIndex >= 0 && !node.closest("[inert], [hidden], [aria-hidden=true], details:not([open]) > :not(summary)"),
  );
}

afterEach(() => {
  cleanup();
  useWorkspaceStore.getState().resetWorkspaceUi();
  vi.restoreAllMocks();
});

describe("Workers overlay focus management", () => {
  it("renders as a modal and returns focus to the opener on Escape", async () => {
    render(<Harness workers={[worker()]} />);
    const trigger = openWorkbench();
    const panel = workbench();
    await waitFor(() => expect(document.activeElement).toBe(panel));
    expect(panel).toHaveAttribute("aria-modal", "true");
    expect(panel).toHaveClass("bench");

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: /workers and pairing/i })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(trigger).toHaveAttribute("aria-expanded", "false");
  });

  it("keeps the workbench open on scroll and switches workers in place", async () => {
    const onClose = vi.fn();
    render(<Harness workers={[worker(), worker({ workerId: "bravo", name: "Bravo" })]} onClose={onClose} />);
    openWorkbench();
    const panel = workbench();
    fireEvent.scroll(panel.querySelector(".fleet-main")!);
    fireEvent.keyDown(panel, { key: "j" });
    expect(detail()).toHaveAttribute("aria-label", "Bravo details");
    fireEvent.keyDown(panel, { key: "ArrowUp" });
    expect(detail()).toHaveAttribute("aria-label", "Alpha details");
    expect(onClose).not.toHaveBeenCalled();
    const json = within(panel).getByRole("button", { name: "JSON" });
    json.focus();
    fireEvent.click(json);
    expect(screen.getByRole("button", { name: "Close Worker JSON" })).toHaveFocus();
    const tree = screen.getByLabelText("Worker JSON tree");
    tree.focus();
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(detail()).toHaveAttribute("aria-label", "Alpha details");
    expect(tree).toHaveFocus();
    fireEvent.keyDown(tree, { key: "Escape" });
    expect(screen.queryByRole("region", { name: "Worker JSON" })).toBeNull();
    expect(json).toHaveFocus();
    expect(workbench()).toBe(panel);
  });

  it("places focus guards around workbench controls", async () => {
    render(<Harness workers={[worker()]} />);
    openWorkbench();
    const panel = workbench();
    await waitFor(() => expect(document.activeElement).toBe(panel));

    const order = focusables(panel);
    const first = order[0];
    const last = order[order.length - 1];
    expect(first).not.toBe(last);

    // Base UI wraps focus with guards. jsdom does not perform browser Tab traversal.
    expect(document.querySelectorAll("[data-base-ui-focus-guard]").length).toBeGreaterThanOrEqual(2);
    expect(panel.contains(first) && panel.contains(last)).toBe(true);
  });
});

describe("Workers pairing validation", () => {
  it("validates the lifetime inline and returns focus to the pairing trigger", async () => {
    render(<Harness workers={[worker()]} />);
    openWorkbench();
    const panel = workbench();
    const openPairing = within(panel).getByRole("button", { name: /^Pair worker$/i });
    openPairing.focus();
    fireEvent.click(openPairing);

    const pairing = await screen.findByRole("region", { name: "Pair a Worker" });
    expect(within(pairing).getByLabelText(/Code lifetime/)).toHaveValue(600);

    fireEvent.change(within(pairing).getByLabelText(/Code lifetime/), {
      target: { value: "0" },
    });
    fireEvent.submit(pairing.querySelector("form") as HTMLFormElement);
    expect(await within(pairing).findByRole("alert")).toHaveTextContent("Enter a positive whole number of seconds.");

    fireEvent.keyDown(pairing, { key: "Escape" });
    expect(screen.queryByRole("region", { name: "Pair a Worker" })).toBeNull();
    expect(panel).toBeInTheDocument();
    await waitFor(() => expect(openPairing).toHaveFocus());
  });
});

describe("Workers administration", () => {
  it("edits the display name and permission tier through the in-place form", async () => {
    const onUpdateWorker = vi.fn(
      async (workerId: string, request: Parameters<UpdateHandler>[1]): Promise<WorkerUpdateResponse> => ({
        workerId,
        permissionTier: request.permissionTier ?? "worker",
        name: request.name ?? null,
        draining: request.draining ?? false,
      }),
    );
    render(
      <Harness workers={[worker({ workerId: "w1", name: null })]} onUpdateWorker={onUpdateWorker} />,
    );
    openWorkbench();
    fireEvent.click(within(workbench()).getByRole("option"));
    await waitFor(() => expect(screen.getByRole("article", { name: /details$/i })).toBeTruthy());
    fireEvent.click(within(detail()).getByRole("button", { name: /^Edit$/i }));

    const form = screen.getByRole("form", { name: /Edit attributes/i });
    fireEvent.change(within(form).getByLabelText(/Display name/i), { target: { value: "Renamed" } });
    fireEvent.click(within(form).getByRole("button", { name: /^Owner$/i }));
    fireEvent.click(within(form).getByRole("button", { name: /^Save$/i }));

    await waitFor(() =>
      expect(onUpdateWorker).toHaveBeenCalledWith("w1", {
        name: "Renamed",
        permissionTier: "owner",
      }),
    );
  });

  it("requires confirmation before rotating or revoking a credential", async () => {
    const onRotateWorker = vi.fn(async (workerId: string) => ({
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
    openWorkbench();
    const panel = workbench();
    fireEvent.click(within(panel).getByRole("option"));
    await waitFor(() => expect(detail()).toBeTruthy());

    fireEvent.click(within(detail()).getByLabelText("More actions"));
    fireEvent.click(screen.getByRole("menuitem", { name: /Rotate credential/i }));
    expect(onRotateWorker).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Confirm rotate" }));
    await waitFor(() => expect(onRotateWorker).toHaveBeenCalledWith("w1"));
    expect(within(detail()).getByText("New credential (shown once)")).toBeInTheDocument();
    expect(within(detail()).getByText("cred-once")).toBeInTheDocument();

    fireEvent.click(within(detail()).getByLabelText("More actions"));
    fireEvent.click(screen.getByRole("menuitem", { name: /^Revoke$/i }));
    expect(within(panel).getByRole("alert")).toHaveTextContent(/cannot be undone/i);
    expect(onRevokeWorker).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Confirm revoke" }));
    await waitFor(() => expect(onRevokeWorker).toHaveBeenCalledWith("w1"));
  });

  it("withholds administrative actions in read-only mode", async () => {
    render(<Harness workers={[worker()]} canManage={false} />);
    openWorkbench();
    const panel = workbench();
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
    openWorkbench();
    const panel = workbench();

    expect(within(panel).getByLabelText("Capacity")).toHaveTextContent("1 / 2 occupied · 1 free");
    expect(within(panel).getByRole("option", { name: /Alpha/ })).toHaveTextContent("0/4 slots · last reported");
    const filters = within(panel).getByRole("group", { name: "Filter Workers by status" });
    expect(within(filters).getByRole("button", { name: /^Online 1$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^Offline 1$/ })).toBeInTheDocument();
    expect(within(filters).getByRole("button", { name: /^Pending 1$/ })).toBeInTheDocument();
    expect(within(filters).queryByRole("button", { name: /^Revoked 0$/ })).toBeNull();
    expect(within(filters).getByRole("button", { name: /^All 3$/ })).toBeInTheDocument();

    const order = Array.from(panel.querySelectorAll<HTMLElement>(".fleet-row")).map((row) => row.dataset.workerId);
    await waitFor(() =>
      expect(panel.querySelector('[data-worker-detail="enrolled"]')).toHaveTextContent("Unavailable"),
    );
    expect(order).toEqual(["wz", "wp", "wa"]);
  });
});

it("keeps focus in the worker name across keystrokes and restores Edit on Escape", async () => {
  render(<Harness workers={[worker()]} />);
  openWorkbench();
  await waitFor(() => expect(workbench()).toHaveFocus());
  const edit = within(workbench()).getByRole("button", { name: "Edit" });
  edit.focus();
  fireEvent.click(edit);
  const input = screen.getByLabelText(/Display name/);
  expect(input).toHaveFocus();
  fireEvent.change(input, { target: { value: "A" } });
  expect(input).toHaveFocus();
  fireEvent.keyDown(input, { key: "Escape" });
  await waitFor(() => expect(edit).toHaveFocus());
  expect(workbench()).toBeInTheDocument();
});

it("gives pairing the first Escape even with an edit tool mounted behind it", async () => {
  render(<Harness workers={[worker(), worker({ workerId: "bravo", name: "Bravo" })]} />);
  openWorkbench();
  const panel = workbench();
  await waitFor(() => expect(panel).toHaveFocus());
  fireEvent.click(within(panel).getByRole("button", { name: "Edit" }));
  const edit = screen.getByLabelText(/Display name/);
  const trigger = within(panel).getByRole("button", { name: /^Pair worker$/i });
  trigger.focus();
  fireEvent.click(trigger);
  const preset = screen.getByRole("button", { name: "30m" });
  fireEvent.keyDown(preset, { key: "ArrowDown" });
  fireEvent.keyDown(preset, { key: "Escape" });
  expect(screen.queryByRole("region", { name: "Pair a Worker" })).toBeNull();
  expect(screen.getByLabelText(/Display name/)).toBe(edit);
  await waitFor(() => expect(trigger).toHaveFocus());
});
