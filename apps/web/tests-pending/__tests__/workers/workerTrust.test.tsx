/**
 * Worker trust, attributes, and Slot occupancy in the Web UI: a pending Worker
 * cannot schedule, the single Security & Trust policy toggles, an Admin edits a
 * Worker's display name, roles, and permission tier through `PATCH /v1/workers/{id}`,
 * and the detail canvas drives Slot occupancy and capability disclosure from the
 * flat `{ slots, capabilities, executorKinds }` inventory.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { GlobalSnapshot, SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatRelativeTime } from "../../format";
import { taskSummary } from "../support/fixtures";
import { idleEventStream, jsonResponse, stubFetch } from "../support/hub";
import {
  appBar,
  connectWorkspace,
  installWorkspaceHub,
  resetWorkspaceTest,
} from "../support/workspace";

function pendingWorker(): WorkerRecord {
  return {
    workerId: "wkr_00000000000a",
    online: true,
    revoked: false,
    approval: "pending",
    permissionTier: "worker",
    activeTasks: 0,
    name: null,
    roles: [],
    inventory: { slots: 2, capabilities: ["docker", "gpu"], executorKinds: ["claude", "codex"] },
    unknownCapabilities: ["gpu"],
    lastSeenAtMs: Date.now(),
  };
}

function snapshot(workers: WorkerRecord[], tasks: SnapshotTaskSummary[]): GlobalSnapshot {
  return {
    schemaVersion: "myrlet.snapshot/v1",
    generatedAtMs: 1,
    eventCursor: 1,
    tasksTruncated: false,
    totalTasks: tasks.length,
    workers,
    tasks,
  };
}

async function openWorkers(): Promise<HTMLElement> {
  fireEvent.click(within(appBar()).getByRole("button", { name: /workers/i }));
  return screen.findByRole("dialog", { name: /workers and pairing/i });
}

function detail(): HTMLElement {
  return screen.getByRole("article", { name: /details$/i });
}

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("Worker trust and attributes", () => {
  let worker: WorkerRecord;
  let tasks: SnapshotTaskSummary[];
  let policies: { requireWorkerApproval: boolean };
  let calls: { method: string; path: string; body: unknown }[];
  let detailCreatedAtMs: number;
  let detailRotatedAtMs: number | null;
  let failWorkerDetail: boolean;

  beforeEach(() => {
    worker = pendingWorker();
    tasks = [taskSummary({ id: "t1", title: "Work", status: "queued" })];
    policies = { requireWorkerApproval: true };
    calls = [];
    detailCreatedAtMs = Date.now() - 48 * 60 * 60 * 1000;
    detailRotatedAtMs = Date.now() - 2 * 60 * 60 * 1000;
    failWorkerDetail = false;
    stubFetch((url, init) => {
      const path = url.replace(/^https?:\/\/[^/]+/, "");
      const method = init.method ?? "GET";
      const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
      calls.push({ method, path, body });
      if (path.startsWith("/v1/events")) return idleEventStream();
      if (path.startsWith("/v1/snapshot")) return jsonResponse(snapshot([worker], tasks));
      if (path.startsWith("/v1/settings/security-trust")) {
        if (method === "PATCH") {
          policies = { ...policies, ...body };
        }
        return jsonResponse(policies);
      }
      if (path.startsWith("/v1/capabilities")) {
        return jsonResponse({
          capabilities: [
            { name: "docker", description: "Docker is available", createdAtMs: 1 },
          ],
        });
      }
      if (path.endsWith("/approve") && method === "POST") {
        worker = { ...worker, approval: "approved" };
        return new Response(null, { status: 204 });
      }
      if (/^\/v1\/workers\/[^/]+$/.test(path) && method === "PATCH") {
        worker = { ...worker, ...body };
        return jsonResponse({
          workerId: worker.workerId,
          permissionTier: worker.permissionTier,
          name: worker.name,
          roles: worker.roles,
        });
      }
      if (path.startsWith("/v1/workers/")) {
        if (failWorkerDetail) {
          return jsonResponse(
            { error: "Unavailable", message: "Worker detail store is unavailable." },
            503,
          );
        }
        return jsonResponse({
          worker,
          permissionTier: worker.permissionTier,
          createdAtMs: detailCreatedAtMs,
          rotatedAtMs: detailRotatedAtMs,
          claimableTaskIds: ["task_claim_1", "task_claim_2"],
        });
      }
      if (path.startsWith("/v1/workers")) {
        return jsonResponse({ workers: [worker] });
      }
      return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
    });
  });

  it("renders a revoked Worker with a re-pair path but no attribute controls", async () => {
    worker = { ...worker, online: false, revoked: true, approval: "revoked" };
    await connectWorkspace();
    await openWorkers();
    const panel = within(detail());

    // The raw `revoked` enum is shown as its mapped fact label.
    expect(panel.getAllByText("Revoked").length).toBeGreaterThan(0);
    // A revoked Worker can be paired again, but its attributes are no longer editable.
    expect(panel.getByRole("button", { name: /^pair again$/i })).toBeInTheDocument();
    expect(panel.queryByRole("button", { name: /^edit$/i })).toBeNull();
  });

  it("shows a short identity in the list and the full copyable ID in the detail", async () => {
    await connectWorkspace();
    const drawer = within(await openWorkers());
    const row = drawer.getByRole("option", { name: /^Worker 0000a —/i });
    expect(row).toHaveTextContent(worker.workerId.slice(-5));
    expect(row).not.toHaveTextContent(worker.workerId);

    const panel = within(detail());
    expect(panel.getByText(worker.workerId)).toBeVisible();
    expect(
      within(detail()).getByRole("button", { name: `Copy Worker ID ${worker.workerId}` }),
    ).toBeVisible();
  });

  it("shows a pending Worker as awaiting approval and approves it", async () => {
    await connectWorkspace();
    const drawer = await openWorkers();
    expect(within(drawer).getAllByText("Awaiting approval").length).toBeGreaterThan(0);

    fireEvent.click(within(drawer).getByRole("button", { name: /approve wkr_00000000000a/i }));
    await waitFor(() => {
      const approve = calls.find((call) => call.path.endsWith("/approve"));
      expect(approve).toBeDefined();
      expect(approve?.method).toBe("POST");
    });
    // The optimistic Hub read flips the presence badge to Online.
    await waitFor(() =>
      expect(within(drawer).getAllByText("Online").length).toBeGreaterThan(0),
    );
  });

  it("flags a capability the Hub does not list and shows the executor default", async () => {
    await connectWorkspace();
    await openWorkers();
    const panel = within(detail());

    const chips = panel.getByRole("list", { name: "Reported capabilities" });
    const gpu = Array.from(chips.querySelectorAll("li")).find((li) =>
      li.textContent?.includes("gpu"),
    );
    expect(gpu).toHaveAttribute("data-unknown", "true");
    expect(gpu?.textContent ?? "").toMatch(/unknown/i);
    expect(panel.getAllByText(/Claude Code/).length).toBeGreaterThan(0);
    expect(panel.getAllByText(/default/).length).toBeGreaterThan(0);
  });

  it("lists an occupied Slot as a clickable row with derived progress counts", async () => {
    worker = {
      ...pendingWorker(),
      approval: "approved",
      activeTasks: 1,
      inventory: {
        slots: 4,
        capabilities: ["Git", "Docker", "Browser", "GPU", "Shell", "Network"],
        executorKinds: ["claude"],
      },
      unknownCapabilities: [],
    };
    tasks = [
      taskSummary({
        id: "validate",
        title: "Verify bundle",
        status: "dispatched",
        claimedWorkerId: worker.workerId,
        slotId: "slot-2",
        executorKind: "claude",
      }),
    ];
    await connectWorkspace();
    await openWorkers();
    const panel = within(detail());
    const button = panel.getByRole("button", { name: "Verify bundle" });
    const row = button.closest("li");
    expect(row).toHaveTextContent("02");
    expect(row).toHaveTextContent("Claude Code");
    expect(row).toHaveTextContent("—");
    // Free Slots remain as dashed rows, not invented Task rows.
    expect(panel.getAllByText("Available slot")).toHaveLength(3);
  });

  it("uses activeTasks for occupancy while showing only loaded Slot assignments", async () => {
    worker = {
      ...pendingWorker(),
      approval: "approved",
      activeTasks: 2,
      inventory: { slots: 4, capabilities: ["docker"], executorKinds: ["claude"] },
    };
    tasks = [
      taskSummary({
        id: "loaded",
        title: "Loaded assignment",
        status: "dispatched",
        claimedWorkerId: worker.workerId,
        slotId: "slot-1",
        executorKind: "claude",
      }),
    ];

    await connectWorkspace();
    await openWorkers();
    const panel = within(detail());
    expect(panel.getByText("Active Slots (2/4)")).toBeInTheDocument();
    expect(panel.getByText("Loaded assignment")).toBeInTheDocument();
    // One claim is not loaded as a Task, and the canvas says so honestly.
    expect(panel.getByText(/1 active claim is not loaded/i)).toBeInTheDocument();  });

  it("loads Worker details once and shows enrollment, rotation, and claimable count", async () => {
    worker = { ...pendingWorker(), approval: "approved" };
    await connectWorkspace();
    await openWorkers();
    const panel = within(detail());

    await waitFor(() => {
      expect(panel.getByText("Enrollment")).toBeInTheDocument();
    });
    const enrolled = document.querySelector<HTMLElement>('[data-worker-detail="enrolled"]');
    expect(enrolled).toHaveTextContent(formatRelativeTime(detailCreatedAtMs));
    expect(enrolled?.querySelector("[title]")?.getAttribute("title")).toMatch(/^Enrolled /);

    // Approval and permission tier render mapped labels, not raw enums.
    expect(panel.getByText("Approved")).toBeInTheDocument();
    expect(panel.getAllByText("Worker", { exact: true }).length).toBeGreaterThan(0);
    const detailReads = calls.filter(
      (call) => call.method === "GET" && call.path === "/v1/workers/wkr_00000000000a",
    );
    expect(detailReads).toHaveLength(1);
  });

  it("keeps a failed Worker detail read non-fatal", async () => {
    worker = { ...pendingWorker(), approval: "approved" };
    failWorkerDetail = true;
    await connectWorkspace();
    await openWorkers();
    const panel = within(detail());

    expect(await panel.findByRole("alert")).toHaveTextContent(/Worker details unavailable/i);
    const enrolled = document.querySelector<HTMLElement>('[data-worker-detail="enrolled"]');
    expect(enrolled).toHaveTextContent("Unavailable");
    expect(panel.getByText(worker.workerId)).toBeVisible();
  });

  it("edits a Worker's name, roles, and permission tier through PATCH", async () => {
    worker = { ...pendingWorker(), approval: "approved" };
    await connectWorkspace();
    await openWorkers();

    fireEvent.click(within(detail()).getByRole("button", { name: /^edit$/i }));
    const form = within(detail()).getByRole("form", { name: /edit attributes/i });

    fireEvent.change(within(form).getByLabelText(/display name/i), {
      target: { value: "Builder One" },
    });
    const roleInput = within(form).getByLabelText(/add role/i);
    fireEvent.change(roleInput, { target: { value: "coding" } });
    fireEvent.keyDown(roleInput, { key: "Enter" });
    fireEvent.change(roleInput, { target: { value: "build" } });
    fireEvent.keyDown(roleInput, { key: "Enter" });
    fireEvent.click(within(form).getByRole("button", { name: /^owner$/i }));
    fireEvent.click(within(form).getByRole("button", { name: /^save$/i }));

    await waitFor(() => {
      const patch = calls.find(
        (call) => call.method === "PATCH" && call.path === "/v1/workers/wkr_00000000000a",
      );
      expect(patch?.body).toEqual({
        name: "Builder One",
        roles: ["coding", "build"],
        permissionTier: "owner",
      });
    });
    // The Hub echoes the stored record, so the detail name becomes the display name.
    await waitFor(() =>
      expect(within(detail()).getByRole("heading", { name: "Builder One" })).toBeInTheDocument(),
    );
    // No configuration review or apply path survives the new contract.
    expect(calls.some((call) => call.path.endsWith("/config/apply"))).toBe(false);
  });

  it("toggles the one Security & Trust policy", async () => {
    await connectWorkspace();
    fireEvent.click(
      within(appBar()).getByRole("button", { name: /settings and theme/i }),
    );
    const settings = await screen.findByRole("menu", { name: /settings/i });
    const approval = within(settings).getByRole("menuitemcheckbox", {
      name: /require worker approval/i,
    });
    expect(approval).toHaveAttribute("aria-checked", "true");
    fireEvent.click(approval);
    await waitFor(() => {
      const patch = calls.find(
        (call) => call.method === "PATCH" && call.path === "/v1/settings/security-trust",
      );
      expect(patch?.body).toEqual({ requireWorkerApproval: false });
    });
    await waitFor(() =>
      expect(
        within(settings).getByRole("menuitemcheckbox", { name: /require worker approval/i }),
      ).toHaveAttribute("aria-checked", "false"),
    );
    // Configuration apply is gone from the contract.
    expect(
      within(settings).queryByRole("menuitemcheckbox", { name: /require config apply/i }),
    ).toBeNull();
  });
});
