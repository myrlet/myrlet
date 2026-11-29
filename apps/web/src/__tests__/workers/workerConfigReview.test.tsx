/**
 * Applying a reviewed configuration pins the exact revision the Admin is looking at.
 *
 * The reviewed body, its revision, and the applied side all come from one Worker Detail
 * read, so a Worker that keeps reporting while an Admin reviews can never cause Apply to
 * submit a body under a different revision. The Global Snapshot carries no revisions and
 * is deliberately not consulted: a newer report in the Snapshot does not invalidate or
 * control an active review. Correctness against a stale Apply is the Hub's atomic check.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type {
  GlobalSnapshot,
  WorkerDetail,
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

function slot(capability: string) {
  return {
    slotId: "mac-default",
    enabled: true,
    advisoryCapacity: null,
    roles: ["coding"],
    capabilities: [{ name: capability, state: "available" as const }],
    executors: [{ id: "claude-code", kind: "claude" as const }],
  };
}

function config(capability: string): WorkerSchedulingConfig {
  return { slots: [slot(capability)] };
}

function worker(overrides: Partial<WorkerRecord> = {}): WorkerRecord {
  return {
    workerId: "wkr_00000000000a",
    online: true,
    revoked: false,
    approval: "approved",
    permissionTier: "worker",
    connectionEpoch: 4,
    lastSeenAtMs: Date.now(),
    activeDeliveries: 0,
    host: { os: "darwin", arch: "arm64", deploymentMode: "native" },
    configurationPending: true,
    ...overrides,
  };
}

function snapshot(record: WorkerRecord): GlobalSnapshot {
  return {
    schemaVersion: "myrlet.snapshot/v1",
    generatedAtMs: 1,
    eventCursor: 1,
    tasksTruncated: false,
    totalTasks: 1,
    workers: [record],
    tasks: [taskSummary({ id: "t1", title: "Work", status: "queued" })],
  };
}

async function openWorkers(review = true): Promise<HTMLElement> {
  fireEvent.click(within(appBar()).getByRole("button", { name: /workers/i }));
  const drawer = await screen.findByRole("dialog", { name: /workers and pairing/i });
  fireEvent.click(within(drawer).getByRole("button", { name: review ? "Review changes" : /macOS/i }));
  return drawer;
}

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("Reviewed configuration revision", () => {
  let record: WorkerRecord;
  // What the next `GET /v1/workers/{id}` returns.
  let detail: WorkerDetail;
  let applies: { revision: number }[];
  let applyStatus: number;
  /** When set, the next Detail read awaits it instead of returning `detail`. */
  let detailForNextRead: Promise<Response> | null = null;

  beforeEach(() => {
    record = worker();
    detail = {
      worker: record,
      reportedRevision: 3,
      appliedRevision: 2,
      appliedConfig: config("rust"),
      reportedConfig: config("gpu"),
      claimableTaskIds: [],
    };
    applies = [];
    applyStatus = 200;
    detailForNextRead = null;
    stubFetch((url, init) => {
      const path = url.replace(/^https?:\/\/[^/]+/, "");
      const method = init.method ?? "GET";
      const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
      if (path.startsWith("/v1/events")) return idleEventStream();
      // The Snapshot reflects the summary only; it never carries revisions.
      if (path.startsWith("/v1/snapshot")) return jsonResponse(snapshot(record));
      if (path.startsWith("/v1/settings/security-trust")) {
        return jsonResponse({
          requireWorkerApproval: true,
          requireConfigurationApply: true,
        });
      }
      if (path.endsWith("/config/apply") && method === "POST") {
        if (applyStatus !== 200) {
          return jsonResponse(
            { error: "ConfigRevisionMismatch", message: "The report changed since you looked." },
            applyStatus,
          );
        }
        applies.push({ revision: body.revision });
        return jsonResponse({ appliedRevision: body.revision });
      }
      if (path.startsWith("/v1/workers/")) {
        if (detailForNextRead !== null) {
          const pending = detailForNextRead;
          detailForNextRead = null; // only one read waits on the controlled response
          return pending;
        }
        return jsonResponse(detail);
      }
      if (path.startsWith("/v1/workers")) {
        return jsonResponse({ workers: [record] });
      }
      return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
    });
  });

  it("labels the reviewed body with the revision it will submit", async () => {
    await connectWorkspace();
    const drawer = await openWorkers();

    const review = within(drawer).getByRole("region", { name: "Configuration review" });
    await waitFor(() => expect(review?.textContent ?? "").toMatch(/Reported rev 3/));
    expect(review?.textContent ?? "").toMatch(/Applied rev 2/);

    const apply = await within(drawer).findByRole("button", { name: /apply revision 3/i });
    fireEvent.click(apply);
    await waitFor(() => expect(applies).toEqual([{ revision: 3 }]));
  });

  it("groups changed, added and removed Slots and shows only affected fields", async () => {
    detail.appliedConfig = { slots: [slot("rust"), { ...slot("git"), slotId: "legacy" }] };
    detail.reportedConfig = { slots: [{ ...slot("gpu"), enabled: false }, { ...slot("git"), slotId: "review", roles: [] }] };
    await connectWorkspace();
    const panel = within(await openWorkers());
    const changed = await panel.findByRole("region", { name: "Changed Slot mac-default" });
    expect(changed).toHaveTextContent("Disabled");
    expect(changed).not.toHaveTextContent(/Capabilities|Harnesses|rust|gpu/);
    const labels = panel.getByRole("region", { name: "Capability changes" });
    expect(labels).toHaveTextContent("Removed rust");
    expect(labels).toHaveTextContent("Added gpu");
    expect(labels).toHaveTextContent("Modified git");
    expect(panel.getByText(/3 Slot changes/)).toHaveTextContent("1 changed · 1 added · 1 removed");
    const added = panel.getByRole("region", { name: "Added Slot review" });
    expect(added).toHaveTextContent("Unknown");
    expect(added).not.toHaveTextContent("Roles");
    expect(added).not.toHaveTextContent("Applied");
    expect(panel.getByRole("region", { name: "Removed Slot legacy" })).not.toHaveTextContent("Reported");
    const review = within(panel.getByRole("region", { name: "Configuration review" }));
    expect(review.getByRole("heading", { name: "Configuration review" })).toHaveFocus();
    fireEvent.click(review.getByRole("button", { name: "Exit review" }));
    expect(panel.getByRole("button", { name: "Review changes" })).toHaveFocus();
    expect(panel.queryByRole("region", { name: "Configuration review" })).toBeNull();
    expect(applies).toEqual([]);
  });

  it("lists item additions and removals and pairs a capability state change", async () => {
    const base = slot("Rust");
    detail.appliedConfig = { slots: [{ ...base, capabilities: [
      ...base.capabilities, { name: "Docker", state: "available" }, { name: "Git", state: "available" },
    ] }] };
    detail.reportedConfig = { slots: [{ ...base, capabilities: [
      { name: "Go", state: "available" }, { name: "Docker", state: "degraded" }, ...base.capabilities,
    ], executors: [...base.executors, { id: "pi-cli", kind: "pi" }] }] };
    await connectWorkspace();
    const panel = within(await openWorkers());
    const changed = await panel.findByRole("region", { name: "Changed Slot mac-default" });
    expect(within(changed).getAllByRole("listitem")).toHaveLength(1);
    expect(changed).toHaveTextContent(/Added pi-cli/i);
    const labels = panel.getByRole("region", { name: "Capability changes" });
    expect(within(labels).getAllByRole("listitem")).toHaveLength(3);
    expect(labels).toHaveTextContent("Added Go");
    expect(labels).toHaveTextContent("Modified Docker");
    expect(labels).toHaveTextContent("Removed Git");
    expect(labels).not.toHaveTextContent(/Rust|Available|Degraded/);
  });

  it("ignores label ordering and discloses a state-only revision before Apply", async () => {
    const base = slot("Git");
    const other = { name: "Docker", state: "available" as const };
    detail.appliedConfig = { slots: [{ ...base, capabilities: [...base.capabilities, other] }] };
    detail.reportedConfig = { slots: [{ ...base, capabilities: [other, ...base.capabilities] }] };
    await connectWorkspace();
    const panel = within(await openWorkers());
    expect(await panel.findByText("No configuration changes.")).toBeVisible();
    detail = { ...detail, reportedRevision: 4, reportedConfig: { slots: [{ ...base,
      capabilities: [{ name: "Docker", state: "degraded" }, ...base.capabilities],
    }] } };
    fireEvent.click(panel.getByRole("button", { name: "Reload report" }));
    const labels = await panel.findByRole("region", { name: "Capability changes" });
    expect(labels).toHaveTextContent("Modified Docker");
    expect(labels).not.toHaveTextContent("Git");
    expect(panel.queryByRole("region", { name: "Changed Slot mac-default" })).toBeNull();
    fireEvent.click(panel.getByRole("button", { name: "Apply revision 4" }));
    await waitFor(() => expect(applies).toEqual([{ revision: 4 }]));
  });

  it("shows a change of default Harness when the same executors are reordered", async () => {
    const base = slot("Git");
    const pi = { id: "pi-cli", kind: "pi" as const };
    detail.appliedConfig = { slots: [{ ...base, executors: [...base.executors, pi] }] };
    detail.reportedConfig = { slots: [{ ...base, executors: [pi, ...base.executors] }] };
    await connectWorkspace();
    const panel = within(await openWorkers());
    const changed = await panel.findByRole("region", { name: "Changed Slot mac-default" });
    expect(changed).toHaveTextContent(/Default Harness.*claude-code.*pi-cli/);
    expect(changed).not.toHaveTextContent("Capabilities");
  });

  it("does not let a newer Snapshot invalidate an active review", async () => {
    await connectWorkspace();
    const drawer = await openWorkers();
    await waitFor(() =>
      expect(within(drawer).getByRole("button", { name: /apply revision 3/i })).toBeInTheDocument(),
    );

    // A new report appears in the Snapshot; it must not disturb the loaded review, whose
    // revision and body came from the Detail read the Admin saw.
    record = worker();
    fireEvent.click(within(drawer).getByRole("button", { name: "Refresh Workers" }));

    // The review is still revision 3 and Apply still submits the displayed body.
    const apply = within(drawer).getByRole("button", { name: /apply revision 3/i });
    expect(apply).toBeInTheDocument();
    fireEvent.click(apply);
    await waitFor(() => expect(applies).toEqual([{ revision: 3 }]));
  });

  it("reports a stale Apply and reloads the newer revision on demand", async () => {
    await connectWorkspace();
    const drawer = await openWorkers();
    const review = within(drawer).getByRole("region", { name: "Configuration review" });
    await waitFor(() =>
      expect(within(drawer).getByRole("button", { name: /apply revision 3/i })).toBeInTheDocument(),
    );

    // The Hub rejects the Apply because a newer report arrived after the review loaded.
    applyStatus = 409;
    fireEvent.click(within(drawer).getByRole("button", { name: /apply revision 3/i }));
    await screen.findByText(/report changed since you looked/i);

    // The Admin reloads explicitly; the newer Detail response updates revision and body
    // together, and a fresh Apply submits the new revision.
    applyStatus = 200;
    detail = {
      ...detail,
      reportedRevision: 4,
      reportedConfig: config("tensor"),
    };
    fireEvent.click(within(drawer).getByRole("button", { name: /reload report/i }));
    await waitFor(() => expect(review?.textContent ?? "").toMatch(/Reported rev 4/));
    const apply = await within(drawer).findByRole("button", { name: /apply revision 4/i });
    fireEvent.click(apply);
    await waitFor(() => expect(applies).toEqual([{ revision: 4 }]));
  });

  it("leaves Apply unavailable when the Detail read fails", async () => {
    // The Snapshot says configuration is pending, so the card tries to load the review,
    // but the Detail read fails. No reviewed pair exists, so Apply stays disabled.
    await connectWorkspace();
    record = worker();
    stubFetch((url) => {
      const path = url.replace(/^https?:\/\/[^/]+/, "");
      if (path.startsWith("/v1/events")) return idleEventStream();
      if (path.startsWith("/v1/snapshot")) return jsonResponse(snapshot(record));
      if (path.startsWith("/v1/settings/security-trust")) {
        return jsonResponse({
          requireWorkerApproval: true,
          requireConfigurationApply: true,
        });
      }
      if (path.startsWith("/v1/workers")) {
        // The Detail read (and the summary list) carry no report; the Detail read is the
        // one the review depends on, and it fails.
        return path.startsWith("/v1/workers/")
          ? jsonResponse({ error: "Unavailable", message: "The Hub is restarting." }, 503)
          : jsonResponse({ workers: [record] });
      }
      return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
    });
    const drawer = await openWorkers();
    // The failure surfaces, and the Apply control is present but disabled (no revision).
    await waitFor(() => expect(drawer.textContent ?? "").toMatch(/restarting/i));
    const apply = within(drawer).getByRole("button", { name: "Apply configuration" });
    expect(apply).toBeDisabled();
  });

  it("keeps Apply unavailable when an explicit reload fails", async () => {
    await connectWorkspace();
    const drawer = await openWorkers();
    await waitFor(() =>
      expect(within(drawer).getByRole("button", { name: /apply revision 3/i })).toBeInTheDocument(),
    );

    // The explicit reload is in flight: Apply is gone while the read is pending, so the
    // previous revision can no longer be submitted by mistake.
    let failDetail: (() => void) | undefined;
    detailForNextRead = new Promise<Response>((resolve) => {
      failDetail = () =>
        resolve(
          jsonResponse({ error: "Unavailable", message: "The Hub is restarting." }, 503),
        );
    });
    fireEvent.click(within(drawer).getByRole("button", { name: /reload report/i }));
    // Apply is disabled for the whole read: its label reflects the in-flight state and no
    // revision is offered.
    await waitFor(() =>
      expect(within(drawer).getByRole("button", { name: /appl/i })).toBeDisabled(),
    );

    failDetail?.();
    // The actual request failure surfaces, and Apply stays unavailable: there is no
    // reviewed pair to submit until a later load succeeds.
    await waitFor(() => expect(drawer.textContent ?? "").toMatch(/restarting/i));
    expect(within(drawer).getByRole("button", { name: "Apply configuration" })).toBeDisabled();
    expect(applies).toEqual([]);

    // A successful reload supplies revision and body together and restores Apply.
    detailForNextRead = null;
    detail = {
      ...detail,
      reportedRevision: 4,
      reportedConfig: config("tensor"),
    };
    fireEvent.click(within(drawer).getByRole("button", { name: /reload report/i }));
    const restored = await within(drawer).findByRole("button", { name: /apply revision 4/i });
    fireEvent.click(restored);
    await waitFor(() => expect(applies).toEqual([{ revision: 4 }]));
  });

  it("reloads applied Slots on explicit Refresh even when nothing is pending", async () => {
    // Automatic Apply is on: a Worker can report a new configuration while
    // configurationPending stays false, so the card is not in review mode. Explicit
    // Refresh must still reload the displayed applied Slots.
    record = worker({ configurationPending: false });
    detail = {
      ...detail,
      worker: record,
      reportedRevision: 2,
      appliedRevision: 2,
      appliedConfig: config("old"),
      reportedConfig: config("old"),
    };
    await connectWorkspace();
    const drawer = await openWorkers(false);
    const card = drawer.querySelector<HTMLElement>('[data-worker-id="wkr_00000000000a"]');
    expect(card).not.toBeNull();
    await waitFor(() =>
      expect(card?.textContent ?? "").toMatch(/old/),
    );

    // A new configuration is applied while configurationPending stays false.
    detail = {
      ...detail,
      reportedRevision: 3,
      appliedRevision: 3,
      appliedConfig: config("fresh"),
      reportedConfig: config("fresh"),
    };
    fireEvent.click(within(drawer).getByRole("button", { name: "Refresh Workers" }));

    await waitFor(() =>
      expect(card?.textContent ?? "").toMatch(/fresh/),
    );
  });

  it("keeps the reviewed pair frozen while the display Detail refreshes", async () => {
    record = worker({ configurationPending: true });
    await connectWorkspace();
    const drawer = await openWorkers();
    await waitFor(() => expect(drawer.textContent ?? "").toMatch(/Reported rev 3/));

    // A newer configuration is applied elsewhere; a Refresh updates the applied side but
    // must not replace the report the Admin is reviewing.
    detail = {
      ...detail,
      reportedRevision: 5,
      appliedRevision: 5,
      appliedConfig: config("newer"),
      reportedConfig: config("newer"),
    };
    fireEvent.click(within(drawer).getByRole("button", { name: "Refresh Workers" }));

    const apply = await within(drawer).findByRole("button", { name: /apply revision 3/i });
    expect(apply).toBeInTheDocument();
    // The applied side caught up; the reviewed pair still shows revision 3.
    await waitFor(() =>
      expect(drawer.querySelector(".worker-config-review")?.textContent ?? "").toMatch(/Applied rev 5/),
    );
    expect(drawer.querySelector(".worker-config-review")?.textContent ?? "").toMatch(/Reported rev 3/);
  });
});
