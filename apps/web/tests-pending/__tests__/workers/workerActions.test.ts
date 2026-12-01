/**
 * Worker inventory predicates and local credential-action lifecycle: pure
 * filters plus the `useWorkerActions` hook, which owns the armed confirmation,
 * the in-flight flag, honest error wording, attribute updates, and unmount safety.
 */

import "@testing-library/jest-dom/vitest";

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubApiError } from "../../api/client";
import type {
  RotateWorkerResponse,
  WorkerRecord,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../../api/types";
import { describeError, describeIssueError } from "../../components/workers/workerErrors";
import { useWorkerActions } from "../../components/workers/useWorkerActions";
import {
  shortWorkerId,
  workerCounts,
  workerMatchesQuery,
  workerSlotsFree,
  workerState,
} from "../../components/workers/workerFilters";
import {
  workerCapabilities,
  workerExecutorKinds,
  workerSlots,
} from "../../model/workerInventory";

function worker(
  overrides: Partial<Omit<WorkerRecord, "inventory">> & {
    inventory?: WorkerRecord["inventory"] | { slots?: number; capabilities?: string[]; executorKinds?: ("claude" | "codex" | "pi" | "process")[] };
  } = {},
): WorkerRecord {
  const { inventory: inventoryOverride, ...rest } = overrides;
  return {
    workerId: "wkr_00000000000a",
    online: true,
    revoked: false,
    approval: "approved",
    permissionTier: "worker",
    activeTasks: 0,
    name: null,
    roles: [],
    inventory:
      inventoryOverride === null
        ? null
        : {
            slots: 2,
            capabilities: ["docker"],
            executorKinds: ["claude", "codex"],
            ...inventoryOverride,
          },
    unknownCapabilities: [],
    lastSeenAtMs: 1_700_000_000_000,
    ...rest,
  };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("worker inventory predicates", () => {
  it("derives revoked before approval, and approval before connection state", () => {
    expect(workerState(worker())).toBe("approved");
    expect(workerState(worker({ online: false }))).toBe("offline");
    expect(workerState(worker({ approval: "pending" }))).toBe("pending");
    expect(workerState(worker({ approval: "pending", online: false }))).toBe("pending");
    expect(workerState(worker({ online: true, revoked: true }))).toBe("revoked");
    expect(workerState(worker({ online: false, revoked: true }))).toBe("revoked");
  });

  it("counts each Worker in exactly one status total", () => {
    const counts = workerCounts([
      worker({ workerId: "w1", inventory: { slots: 4 } }),
      worker({ workerId: "w2", online: false, inventory: { slots: 2 } }),
      worker({ workerId: "w3", revoked: true, inventory: { slots: 8 } }),
      worker({ workerId: "w4", approval: "pending", inventory: { slots: 0 } }),
    ]);
    expect(counts).toEqual({
      registered: 4,
      revoked: 1,
      online: 1,
      offline: 1,
      pending: 1,
      slots: 14,
    });
  });

  it("matches the Worker ID, attributes, and reported inventory", () => {
    const record = worker({
      name: "Builder One",
      roles: ["coding"],
      inventory: { capabilities: ["docker"], executorKinds: ["claude"] },
      unknownCapabilities: ["gpu"],
    });
    for (const query of ["00000000000a", "builder one", "coding", "docker", "gpu", "claude"]) {
      expect(workerMatchesQuery(record, query)).toBe(true);
    }
    expect(workerMatchesQuery(record, "windows")).toBe(false);
    expect(workerMatchesQuery(record, "")).toBe(true);
  });

  it("counts free Slots from reported capacity minus active claims, never below zero", () => {
    const free = workerSlotsFree([
      worker({ workerId: "w1", inventory: { slots: 4 }, activeTasks: 1 }),
      worker({ workerId: "w2", online: false, inventory: { slots: 2 } }),
    ]);
    expect(free).toEqual({ free: 5, total: 6 });
    // A stale Snapshot can report more claims than capacity; free clamps at 0.
    expect(workerSlotsFree([worker({ activeTasks: 9, inventory: { slots: 2 } })])).toEqual({
      free: 0,
      total: 2,
    });
  });

  it("shortens a Worker ID to its five-character suffix", () => {
    expect(shortWorkerId("wkr_00000000000a")).toBe("0000a");
  });

  it("reads absent inventory as zero Slots and no executors, never a guess", () => {
    const record = worker({ inventory: null, unknownCapabilities: [] });
    expect(workerSlots(record)).toBe(0);
    expect(workerCapabilities(record)).toEqual([]);
    expect(workerExecutorKinds(record)).toEqual([]);
    expect(workerCounts([record]).slots).toBe(0);
    // An unreported inventory is still matchable by ID and attributes.
    expect(workerMatchesQuery(record, "00000000000a")).toBe(true);
  });
});

describe("worker error wording", () => {
  it("keeps the Hub message and prefixes the HTTP status only for issuance", () => {
    const rejected = new HubApiError(409, "Conflict", "That code is already spent.");
    expect(describeIssueError(rejected)).toBe("HTTP 409: That code is already spent.");
    expect(describeError(rejected)).toBe("That code is already spent.");
    expect(describeIssueError(new Error("offline"))).toBe("offline");
    expect(describeError("not an error")).toBe("The Hub command could not be completed.");
  });
});

describe("useWorkerActions", () => {
  function setup(
    rotate: (workerId: string) => Promise<RotateWorkerResponse> = async () => ({
      hubId: "hub_test",
      workerId: "wkr_00000000000a",
      credential: "cred-once",
    }),
    revoke: (workerId: string) => Promise<void> = async () => undefined,
    options: {
      readonly onApproveWorker?: (workerId: string) => Promise<void>;
      readonly onUpdateWorker?: (
        workerId: string,
        request: WorkerUpdateRequest,
      ) => Promise<WorkerUpdateResponse>;
    } = {},
  ) {
    const onRotateWorker = vi.fn(rotate);
    const onRevokeWorker = vi.fn(revoke);
    const onApproveWorker = vi.fn(options.onApproveWorker ?? (async () => undefined));
    const onUpdateWorker = vi.fn(
      options.onUpdateWorker ??
        (async (_workerId, request) => ({
          workerId: "wkr_00000000000a",
          permissionTier: request.permissionTier ?? "worker",
          name: request.name ?? null,
          roles: request.roles ?? [],
        })),
    );
    const hook = renderHook(() =>
      useWorkerActions({
        workerId: "wkr_00000000000a",
        onApproveWorker,
        onUpdateWorker,
        onRotateWorker,
        onRevokeWorker,
      }),
    );
    return {
      onRotateWorker,
      onRevokeWorker,
      onApproveWorker,
      onUpdateWorker,
      ...hook,
    };
  }

  it("arms a confirmation without calling the Hub, then rotates and keeps the once-shown credential", async () => {
    const { result, onRotateWorker } = setup();
    expect(result.current.pending).toBeNull();

    act(() => result.current.request("rotate"));
    expect(result.current.pending).toBe("rotate");
    expect(onRotateWorker).not.toHaveBeenCalled();

    await act(async () => result.current.rotate());
    expect(onRotateWorker).toHaveBeenCalledWith("wkr_00000000000a");
    expect(result.current.pending).toBeNull();
    expect(result.current.busy).toBe(false);
    expect(result.current.rotatedCredential).toBe("cred-once");
  });

  it("cancels an armed confirmation without a request", () => {
    const { result, onRevokeWorker } = setup();
    act(() => result.current.request("revoke"));
    act(() => result.current.cancel());
    expect(result.current.pending).toBeNull();
    expect(onRevokeWorker).not.toHaveBeenCalled();
  });

  it("keeps the confirmation armed and reports the honest failure when revoke fails", async () => {
    const failure = new HubApiError(500, "Internal", "The Hub returned status 500.");
    const { result } = setup(undefined, async () => {
      throw failure;
    });
    act(() => result.current.request("revoke"));
    await act(async () => result.current.revoke());

    expect(result.current.pending).toBe("revoke");
    expect(result.current.error).toBe("The Hub returned status 500.");
    expect(result.current.busy).toBe(false);
    expect(result.current.rotatedCredential).toBeNull();
  });

  it("clears a previously shown credential once revoke succeeds", async () => {
    const { result } = setup();
    act(() => result.current.request("rotate"));
    await act(async () => result.current.rotate());
    expect(result.current.rotatedCredential).toBe("cred-once");

    act(() => result.current.request("revoke"));
    await act(async () => result.current.revoke());
    expect(result.current.rotatedCredential).toBeNull();
    expect(result.current.pending).toBeNull();
  });

  it("drops a response that lands after the card unmounts", async () => {
    let release!: () => void;
    const gate = new Promise<RotateWorkerResponse>((resolve) => {
      release = () => resolve({
        hubId: "hub_test",
        workerId: "wkr_00000000000a",
        credential: "late",
      });
    });
    const { result, unmount } = setup(() => gate);
    act(() => result.current.request("rotate"));
    let rotation!: Promise<void>;
    act(() => {
      rotation = result.current.rotate();
    });
    unmount();
    await act(async () => {
      release();
      await rotation;
    });
    // No state update after unmount: React would warn and the credential would
    // be lost with the card anyway.
    expect(result.current.rotatedCredential).toBeNull();
  });

  it("approves through the shared busy and error state", async () => {
    const { result, onApproveWorker } = setup(undefined, undefined, {
      onApproveWorker: async () => {
        throw new HubApiError(503, "Unavailable", "The Hub is restarting.");
      },
    });
    await act(async () => result.current.approve());
    expect(onApproveWorker).toHaveBeenCalledWith("wkr_00000000000a");
    expect(result.current.error).toBe("The Hub is restarting.");
    expect(result.current.busy).toBe(false);
  });

  it("persists Worker attributes and reports a rejected update", async () => {
    const onUpdateWorker = vi.fn(
      async (
        _workerId: string,
        request: WorkerUpdateRequest,
      ): Promise<WorkerUpdateResponse> => ({
        workerId: "wkr_00000000000a",
        permissionTier: request.permissionTier ?? "worker",
        name: request.name ?? null,
        roles: request.roles ?? [],
      }),
    );
    const { result } = setup(undefined, undefined, { onUpdateWorker });

    let saved = false;
    await act(async () => {
      saved = await result.current.update({ name: "Builder", roles: ["coding"], permissionTier: "owner" });
    });
    expect(saved).toBe(true);
    expect(onUpdateWorker).toHaveBeenCalledWith("wkr_00000000000a", {
      name: "Builder",
      roles: ["coding"],
      permissionTier: "owner",
    });

    onUpdateWorker.mockRejectedValueOnce(new HubApiError(400, "InvalidInput", "Name is too long."));
    await act(async () => {
      saved = await result.current.update({ name: "x".repeat(80) });
    });
    expect(saved).toBe(false);
    expect(result.current.error).toBe("Name is too long.");
  });
});
