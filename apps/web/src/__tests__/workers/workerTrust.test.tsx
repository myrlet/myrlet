/**
 * Worker trust, attributes, and Slot occupancy in the Web UI: a pending Worker
 * cannot schedule, the single Security & Trust policy toggles, an Admin edits a
 * Worker's display name, roles, and permission tier through `PATCH /v1/workers/{id}`,
 * and the summary drives Slot occupancy and capability disclosure from the flat
 * `{ slots, capabilities, executorKinds }` inventory.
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
    const drawer = within(await openWorkers());

    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));
    const facts = document.querySelector<HTMLElement>(".worker-facts");
    expect(facts).not.toBeNull();
    // The raw `revoked` enum is shown as its mapped fact label.
    expect(within(facts as HTMLElement).getByText("Revoked")).toBeInTheDocument();
    // A revoked Worker can be paired again, but its attributes are no longer editable.
    expect(drawer.getByRole("button", { name: /^pair again$/i })).toBeInTheDocument();
    expect(drawer.queryByRole("button", { name: /edit attributes/i })).toBeNull();
  });

  it("shows a short identity and reveals the full copyable ID in Details", async () => {
    await connectWorkspace();
    const drawer = within(await openWorkers());
    const summary = drawer.getByRole("button", { name: /^Worker 0000a —/i });
    // The short ID suffix names the summary; the full ID stays in Details.
    expect(summary).toHaveTextContent(worker.workerId.slice(-5));
    expect(summary).not.toHaveTextContent(worker.workerId);
    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));
    expect(drawer.getByText(worker.workerId)).toBeVisible();
    expect(drawer.getByRole("button", { name: "Copy Worker ID" })).toBeVisible();
  });

  it("shows a pending Worker as awaiting approval and approves it", async () => {
    await connectWorkspace();
    const drawer = await openWorkers();
    const card = drawer.querySelector<HTMLElement>('[data-worker-id="wkr_00000000000a"]');
    expect(card).not.toBeNull();
    expect(card?.querySelector(".status-badge")?.textContent ?? "").toMatch(
      /awaiting approval/i,
    );

    fireEvent.click(within(drawer).getByRole("button", { name: /approve wkr_00000000000a/i }));
    await waitFor(() => {
      const approve = calls.find((call) => call.path.endsWith("/approve"));
      expect(approve).toBeDefined();
      expect(approve?.method).toBe("POST");
    });
    await waitFor(() =>
      expect(card?.querySelector(".status-badge")?.textContent).toBe("Online"),
    );
  });

  it("shows Flat inventory and flags a capability the Hub does not list", async () => {
    await connectWorkspace();
    const drawer = await openWorkers();
    const card = drawer.querySelector<HTMLElement>('[data-worker-id="wkr_00000000000a"]');
    expect(card).not.toBeNull();

    expect(card?.querySelector('[data-inventory="slots"]')?.textContent).toMatch(
      /2 · slot-1…slot-2/,
    );
    // Capabilities appear once, on the summary chip list; the duplicate inventory
    // column is gone and `gpu`, being unlisted, is flagged.
    expect(card?.querySelector('[data-inventory="capabilities"]')).toBeNull();
    const chips = within(card as HTMLElement).getByRole("list", {
      name: "Reported capabilities",
    });
    const gpu = Array.from(chips.querySelectorAll("li")).find((li) =>
      li.textContent?.includes("gpu"),
    );
    expect(gpu).toHaveAttribute("data-unknown", "true");
    expect(gpu?.textContent ?? "").toMatch(/unknown/i);
    // Executor kinds are shown with the first marked as the default.
    expect(card?.textContent ?? "").toMatch(/Claude Code/);
    expect(card?.textContent ?? "").toMatch(/default/);
  });

  it("matches Tasks to Slot ordinals and keeps extra capabilities behind a disclosure", async () => {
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
    const panel = within(await openWorkers());
    // Open the first Worker's runtime so its Slot assignments render.
    fireEvent.click(panel.getByRole("button", { name: /worker 0000a/i }));
    const row = (await panel.findByText("Verify bundle", { exact: true })).closest("li");
    // The Task's claim lands on the Slot named by its `slotId`, numbered by ordinal.
    expect(row).toHaveTextContent("02");
    expect(row).toHaveTextContent("Assigned");
    expect(row).toHaveTextContent("Claude Code");
    expect(row).toHaveTextContent("No Progress");
    expect(row).not.toHaveTextContent("slot-2");
    // The capability disclosure is collapsed after opening the runtime; reopen it.
    fireEvent.click(panel.getByRole("button", { name: /worker 0000a/i }));
    const labels = within(panel.getByRole("list", { name: "Reported capabilities" }));
    expect(labels.getAllByRole("listitem")).toHaveLength(4);
    fireEvent.click(panel.getByRole("button", { name: "+2 more" }));
    expect(labels.getAllByRole("listitem")).toHaveLength(6);
    fireEvent.click(panel.getByRole("button", { name: "Show less" }));
    expect(labels.getAllByRole("listitem")).toHaveLength(4);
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
    const panel = within(await openWorkers());
    const summary = panel.getByRole("button", { name: /2\/4 Slots occupied/i });
    expect(summary).toHaveTextContent("2/4");
    expect(panel.getByText(/1 active claim not loaded/)).toBeInTheDocument();
    expect(panel.getByText("Loaded assignment")).toBeInTheDocument();
    expect(panel.queryByText("2 available")).toBeInTheDocument();
  });

  it("loads Worker details once and shows enrollment, rotation, and claimable count", async () => {
    worker = { ...pendingWorker(), approval: "approved" };
    await connectWorkspace();
    const drawer = within(await openWorkers());

    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));

    await waitFor(() => {
      expect(drawer.getByText("Claimable tasks")).toBeInTheDocument();
    });
    const enrolled = document.querySelector<HTMLElement>(
      '[data-worker-detail="enrolled"]',
    );
    const rotated = document.querySelector<HTMLElement>(
      '[data-worker-detail="rotated"]',
    );
    const claimable = document.querySelector<HTMLElement>(
      '[data-worker-detail="claimable"]',
    );
    expect(enrolled).toHaveTextContent(formatRelativeTime(detailCreatedAtMs));
    expect(enrolled?.querySelector("[title]")?.getAttribute("title")).toMatch(/^Enrolled /);
    expect(rotated).toHaveTextContent(formatRelativeTime(detailRotatedAtMs));
    expect(rotated?.querySelector("[title]")?.getAttribute("title")).toMatch(
      /^Credential rotated /,
    );
    expect(claimable).toHaveTextContent("2");

    // Approval and permission tier render mapped labels, not raw enums.
    const facts = document.querySelector<HTMLElement>(".worker-facts");
    expect(facts).not.toBeNull();
    expect(within(facts as HTMLElement).getByText("Approved")).toBeInTheDocument();
    expect(within(facts as HTMLElement).getByText("Worker", { exact: true })).toBeInTheDocument();

    const detailReads = calls.filter(
      (call) =>
        call.method === "GET" &&
        call.path === "/v1/workers/wkr_00000000000a",
    );
    expect(detailReads).toHaveLength(1);
    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));
    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));
    expect(
      calls.filter(
        (call) =>
          call.method === "GET" &&
          call.path === "/v1/workers/wkr_00000000000a",
      ),
    ).toHaveLength(1);
  });

  it("keeps a failed Worker detail read non-fatal", async () => {
    worker = { ...pendingWorker(), approval: "approved" };
    detailRotatedAtMs = null;
    failWorkerDetail = true;
    await connectWorkspace();
    const drawer = within(await openWorkers());

    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));
    expect(await drawer.findByRole("alert")).toHaveTextContent(
      /Worker details unavailable/i,
    );
    const rotated = document.querySelector<HTMLElement>(
      '[data-worker-detail="rotated"]',
    );
    expect(rotated).toHaveTextContent("Unavailable");
    expect(drawer.getByText(worker.workerId)).toBeVisible();
  });

  it("states a null rotation timestamp as not rotated or unknown", async () => {
    worker = { ...pendingWorker(), approval: "approved" };
    detailRotatedAtMs = null;
    await connectWorkspace();
    const drawer = within(await openWorkers());

    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));
    await waitFor(() => {
      expect(document.querySelector('[data-worker-detail="rotated"]')).toHaveTextContent(
        "Not rotated or unknown",
      );
    });
  });

  it("marks an unreported inventory instead of inventing Slots or executors", async () => {
    worker = { ...pendingWorker(), inventory: null, unknownCapabilities: [] };
    await connectWorkspace();
    const drawer = await openWorkers();
    const card = drawer.querySelector<HTMLElement>('[data-worker-id="wkr_00000000000a"]');
    expect(card?.querySelector('[data-inventory="slots"]')?.textContent).toMatch(/not reported/i);
    expect(card?.textContent ?? "").toMatch(/Inventory not reported/);
    expect(card?.textContent ?? "").not.toMatch(/never claims/);
  });

  it("edits a Worker's name, roles, and permission tier through PATCH", async () => {
    worker = { ...pendingWorker(), approval: "approved" };
    await connectWorkspace();
    const drawer = await openWorkers();

    fireEvent.click(within(drawer).getByRole("button", { name: /edit attributes/i }));
    const form = within(drawer).getByRole("form", { name: /edit attributes/i });

    fireEvent.change(within(form).getByLabelText(/display name/i), {
      target: { value: "Builder One" },
    });
    fireEvent.change(within(form).getByLabelText(/roles/i), {
      target: { value: "coding, build" },
    });
    fireEvent.click(within(form).getByRole("button", { name: /^owner$/i }));
    fireEvent.click(within(form).getByRole("button", { name: /save attributes/i }));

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
    // The Hub echoes the stored record, so the card title becomes the display name.
    await waitFor(() =>
      expect(within(drawer).getByText("Builder One")).toBeInTheDocument(),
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
