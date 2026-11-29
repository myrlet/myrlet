/**
 * Worker trust and attributes in the Web UI: a pending Worker cannot schedule, the
 * single Security & Trust policy toggles, and an Admin edits a Worker's display
 * name, roles, and permission tier through `PATCH /v1/workers/{id}`.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { GlobalSnapshot, WorkerRecord } from "../../api/types";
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
    name: null,
    roles: [],
    slots: 2,
    capabilities: ["docker", "gpu"],
    executorKinds: ["claude", "codex"],
    unknownCapabilities: ["gpu"],
    lastSeenAtMs: Date.now(),
  };
}

function snapshot(workers: WorkerRecord[]): GlobalSnapshot {
  return {
    schemaVersion: "myrlet.snapshot/v1",
    generatedAtMs: 1,
    eventCursor: 1,
    tasksTruncated: false,
    totalTasks: 1,
    workers,
    tasks: [taskSummary({ id: "t1", title: "Work", status: "queued" })],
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
  let policies: { requireWorkerApproval: boolean };
  let calls: { method: string; path: string; body: unknown }[];

  beforeEach(() => {
    worker = pendingWorker();
    policies = { requireWorkerApproval: true };
    calls = [];
    stubFetch((url, init) => {
      const path = url.replace(/^https?:\/\/[^/]+/, "");
      const method = init.method ?? "GET";
      const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
      calls.push({ method, path, body });
      if (path.startsWith("/v1/events")) return idleEventStream();
      if (path.startsWith("/v1/snapshot")) return jsonResponse(snapshot([worker]));
      if (path.startsWith("/v1/settings/security-trust")) {
        if (method === "PATCH") {
          policies = { ...policies, ...body };
        }
        return jsonResponse(policies);
      }
      if (path.startsWith("/v1/capabilities")) {
        return jsonResponse([
          { name: "docker", description: "Docker is available", createdAtMs: 1 },
        ]);
      }
      if (path.endsWith("/approve") && method === "POST") {
        worker = { ...worker, approval: "approved" };
        return new Response(null, { status: 204 });
      }
      if (/^\/v1\/workers\/[^/]+$/.test(path) && method === "PATCH") {
        worker = { ...worker, ...body };
        return jsonResponse(worker);
      }
      if (path.startsWith("/v1/workers/")) {
        return jsonResponse({ worker, claimableTaskIds: [] });
      }
      if (path.startsWith("/v1/workers")) {
        return jsonResponse({ workers: [worker] });
      }
      return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
    });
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
    // `docker` is listed; `gpu` is reported but not listed, so it is flagged.
    const gpu = card?.querySelector('.capability-chip[data-unknown="true"]');
    expect(gpu?.textContent ?? "").toMatch(/gpu/);
    expect(gpu?.textContent ?? "").toMatch(/unknown/i);
    expect(card?.querySelector(".capability-chip[data-unknown='true']")?.getAttribute("title"))
      .toMatch(/not in the Hub capability list/i);
    // Executor kinds are shown with the first marked as the default.
    expect(card?.textContent ?? "").toMatch(/Claude Code/);
    expect(card?.textContent ?? "").toMatch(/default/);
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
