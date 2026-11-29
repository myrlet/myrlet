/**
 * Worker trust in the Web UI: a pending Worker cannot schedule, a changed report
 * stays under review until the exact revision is applied, and the Security &
 * Trust settings change one policy without touching the other.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type {
  GlobalSnapshot,
  SnapshotTaskSummary,
  WorkerRecord,
  WorkerSchedulingConfig,
} from "../../api/types";
import { taskSummary } from "../support/fixtures";
import { idleEventStream, jsonResponse, stubFetch } from "../support/hub";
import {
  appBar,
  connectWorkspace,
  installWorkspaceHub,
  resetWorkspaceTest,
} from "../support/workspace";

const SLOT = (capability: string) => ({
  slotId: "mac-default",
  enabled: true,
  advisoryCapacity: null,
  roles: ["coding"],
  capabilities: [{ name: capability, state: "available" as const }],
  executors: [{ id: "claude-code", kind: "claude" as const }],
});

function appliedConfig(capability: string): WorkerSchedulingConfig {
  return { slots: [SLOT(capability)] };
}

function pendingWorker(): WorkerRecord {
  return {
    workerId: "wkr_00000000000a",
    online: true,
    revoked: false,
    approval: "pending",
    permissionTier: "worker",
    connectionEpoch: 4,
    lastSeenAtMs: Date.now(),
    activeDeliveries: 0,
    host: { os: "darwin", arch: "arm64", deploymentMode: "native" },
    configurationPending: true,
  };
}

function reviewWorker(): WorkerRecord {
  return {
    ...pendingWorker(),
    approval: "approved",
    permissionTier: "worker",
    configurationPending: true,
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

describe("Worker trust", () => {
  let worker: WorkerRecord;
  let tasks: SnapshotTaskSummary[];
  let reported: WorkerSchedulingConfig | null;
  // The Detail-only fields the Snapshot does not carry.
  let detailReportedRevision: number | null;
  let detailAppliedRevision: number | null;
  let detailAppliedConfig: WorkerSchedulingConfig | null;
  let policies: { requireWorkerApproval: boolean; requireConfigurationApply: boolean };
  let calls: { method: string; path: string; body: unknown }[];

  beforeEach(() => {
    worker = pendingWorker();
    tasks = [taskSummary({ id: "t1", title: "Work", status: "queued" })];
    reported = null;
    detailReportedRevision = 1;
    detailAppliedRevision = null;
    detailAppliedConfig = null;
    policies = { requireWorkerApproval: true, requireConfigurationApply: true };
    calls = [];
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
      if (path.endsWith("/config/apply") && method === "POST") {
        detailAppliedRevision = body.revision;
        detailAppliedConfig = reported;
        worker = {
          ...worker,
          configurationPending: detailReportedRevision !== detailAppliedRevision,
        };
        return jsonResponse({ appliedRevision: body.revision });
      }
      if (path.endsWith("/approve") && method === "POST") {
        worker = { ...worker, approval: "approved" };
        return new Response(null, { status: 204 });
      }
      if (path.endsWith("/permission-tier") && method === "PATCH") {
        worker = { ...worker, permissionTier: body.permissionTier };
        return jsonResponse({ workerId: worker.workerId, permissionTier: worker.permissionTier });
      }
      if (path.startsWith("/v1/workers/")) {
        return jsonResponse({
          worker,
          reportedRevision: detailReportedRevision,
          appliedRevision: detailAppliedRevision,
          appliedConfig: detailAppliedConfig,
          reportedConfig: reported,
          claimableTaskIds: worker.approval === "approved" ? ["t1"] : [],
        });
      }
      if (path.startsWith("/v1/workers")) {
        return jsonResponse({ workers: [worker] });
      }
      return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
    });
  });

  it("shows the Worker tier and claimable tasks, and changes the tier only after confirmation", async () => {
    worker = { ...worker, approval: "approved", configurationPending: false };
    await connectWorkspace();
    const drawer = within(await openWorkers());

    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));
    await drawer.findByRole("region", { name: "Queued task matches" });
    expect(drawer.getByText("t1", { selector: "li" })).toBeInTheDocument();

    fireEvent.click(drawer.getByLabelText("More actions"));
    fireEvent.click(drawer.getByRole("button", { name: "Change tier" }));
    expect(calls.some((call) => call.path.endsWith("/permission-tier"))).toBe(false);
    fireEvent.click(drawer.getByRole("button", { name: "Set tier to owner" }));
    expect(await drawer.findByText("owner", { selector: "dd" })).toBeInTheDocument();
    expect(calls).toContainEqual({
      path: `/v1/workers/${worker.workerId}/permission-tier`,
      method: "PATCH",
      body: { permissionTier: "owner" },
    });
  });

  it("lists each applied capability once on the Worker and leaves it out of the Slot rows", async () => {
    worker = { ...worker, approval: "approved", configurationPending: false };
    detailAppliedConfig = { slots: [
      { ...SLOT("Git"), slotId: "build" },
      { ...SLOT("Git"), slotId: "review", capabilities: [
        { name: "Git", state: "degraded" }, { name: "Browser", state: "unavailable" },
      ] },
    ] };
    await connectWorkspace();
    const panel = within(await openWorkers());
    expect(await panel.findByText("Browser", { exact: true })).toBeVisible();
    expect(panel.getAllByText("Git", { exact: true })).toHaveLength(1);
    const ledger = panel.getByRole("region", { name: "Slot assignments" });
    expect(ledger).not.toHaveTextContent(/Git|Browser|Degraded|Unavailable/);
    expect(panel.queryByText(/capability alerts/i)).toBeNull();
  });

  it("matches Tasks to Slot ordinals and keeps extra capabilities behind a disclosure", async () => {
    worker = { ...reviewWorker(), configurationPending: false, activeDeliveries: 1 };
    detailAppliedConfig = { slots: [SLOT("Git"), { ...SLOT("Docker"), slotId: "validation",
      capabilities: ["Docker", "Browser", "GPU", "Shell", "Network"].map(name => ({ name, state: "available" })),
    }] };
    tasks.push(taskSummary({ id: "validate", title: "Verify bundle", status: "dispatched", currentDelivery: {
      id: "delivery-validate", taskId: "validate", workerId: worker.workerId, slotId: "validation",
      executorId: "claude-code", state: "accepted", connectionEpoch: 4,
      cancelState: null, cancelReason: null, createdAtMs: 1, updatedAtMs: 1, progress: null,
    } }));
    await connectWorkspace();
    const panel = within(await openWorkers());
    const row = (await panel.findByText("Verify bundle", { exact: true })).closest("li");
    expect(row).toHaveTextContent("02");
    expect(row).toHaveTextContent("Assigned");
    expect(row).toHaveTextContent("Claude Code");
    expect(row).not.toHaveTextContent("validation");
    const labels = within(panel.getByRole("list", { name: "Configured capabilities" }));
    expect(labels.getAllByRole("listitem")).toHaveLength(4);
    fireEvent.click(panel.getByRole("button", { name: "+2 more" }));
    expect(labels.getAllByRole("listitem")).toHaveLength(6);
    fireEvent.click(panel.getByRole("button", { name: "Show less" }));
    expect(labels.getAllByRole("listitem")).toHaveLength(4);
  });

  it("renders a revoked Worker without pairing or tier controls", async () => {
    worker = { ...worker, online: false, revoked: true, approval: "revoked" };
    await connectWorkspace();
    const drawer = within(await openWorkers());

    fireEvent.click(drawer.getByRole("button", { name: "Worker details" }));
    expect(await drawer.findByText("No matches returned in the bounded preview.")).toBeInTheDocument();
    expect(drawer.queryByRole("button", { name: /pair again|change tier/i })).toBeNull();
  });

  it("shows a short identity and reveals the full copyable ID in Details", async () => {
    await connectWorkspace();
    const drawer = within(await openWorkers());
    const summary = drawer.getByRole("button", { name: /macOS/i });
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

  it("applies exactly the revision under review after the Admin inspects it", async () => {
    worker = reviewWorker();
    detailReportedRevision = 3;
    detailAppliedRevision = 2;
    detailAppliedConfig = appliedConfig("rust");
    reported = appliedConfig("gpu");
    await connectWorkspace();
    const drawer = await openWorkers();

    fireEvent.click(within(drawer).getByRole("button", { name: "Review changes" }));
    const review = await within(drawer).findByRole("region", { name: "Configuration review" });
    await within(review).findByRole("region", { name: "Capability changes" });
    expect(review).toHaveTextContent("rust");
    expect(review).toHaveTextContent("gpu");
    const apply = await within(drawer).findByRole("button", { name: /apply revision 3/i });
    fireEvent.click(apply);
    await waitFor(() => {
      const posted = calls.find((call) => call.path.endsWith("/config/apply"));
      expect(posted?.body).toEqual({ revision: 3 });
    });
    // The review never turns into an approval of the newer report.
    expect(calls.some((call) => call.path.endsWith("/approve"))).toBe(false);
  });

  it("toggles one Security & Trust policy and leaves the other stored", async () => {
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
    expect(
      within(settings).getByRole("menuitemcheckbox", { name: /require config apply/i }),
    ).toHaveAttribute("aria-checked", "true");
  });
});
