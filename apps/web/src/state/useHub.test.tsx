/**
 * Snapshot refresh failure recovery.
 *
 * A Snapshot refresh is the only way stale view state is replaced. A transient
 * failure must therefore degrade the reported connection, keep the last
 * Snapshot visible, and retry with bounded backoff; a rejected token stays
 * terminal, and a refresh that belongs to a replaced session must never touch
 * the new session's state.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { HubApiError } from "../api/http";
import type {
  GlobalSnapshot,
  HubEventKind,
  HubStreamEvent,
  SecurityTrustSettings,
  Space,
  TaskReadResponse,
  TaskTreeResponse,
} from "../api/types";
import { deferred, emptyRoundStats, makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { useHub } from "./useHub";
import { useObservations } from "./useObservations";
import { useRoundDetail, useTaskRoundHistory } from "./useRoundHistory";
import { useWorkspaceStore } from "./useWorkspaceStore";

const control = vi.hoisted(() => ({
  snapshot: vi.fn(),
  settings: vi.fn(),
  updateSettings: vi.fn(),
  round: vi.fn(),
  rounds: vi.fn(),
  activity: vi.fn(),
  spaces: vi.fn(),
  createCapability: vi.fn(),
  deleteCapability: vi.fn(),
  task: vi.fn(),
  tree: vi.fn(),
  openEvents: vi.fn(),
}));

interface StreamHandlers {
  onOpen?: () => void;
  onEvent: (event: HubStreamEvent) => void;
}

let streamHandlers: StreamHandlers | null = null;
let resolveOpenOutcome: (outcome: string) => void = () => undefined;

vi.mock("../api/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/client")>();

  class MockHubClient {
    readonly baseUrl: string;

    constructor(options: { baseUrl: string }) {
      this.baseUrl = options.baseUrl;
    }

    async listCapabilities() { return { capabilities: [] }; }
    createCapability = control.createCapability;
    deleteCapability = control.deleteCapability;
    updateSecurityTrust = control.updateSettings;
    getTaskRound = control.round;
    getTaskRounds = control.rounds;
    getTaskActivity = control.activity;

    getSnapshot(signal?: AbortSignal): Promise<GlobalSnapshot> {
      return control.snapshot(this, signal);
    }

    getTask(taskId: string, signal?: AbortSignal): Promise<TaskReadResponse> {
      return control.task(this, taskId, signal);
    }

    getTaskTree(
      taskId: string,
      direction: string,
      maxDepth: number,
      limit: number,
      signal?: AbortSignal,
    ): Promise<TaskTreeResponse> {
      return control.tree(this, taskId, direction, maxDepth, limit, signal);
    }

    getSecurityTrust(signal?: AbortSignal): Promise<SecurityTrustSettings> {
      return control.settings(this, signal);
    }

    listSpaces(): Promise<{ spaces: Space[] }> {
      return control.spaces(this);
    }

    openEvents(
      signal: AbortSignal,
      handlers: StreamHandlers,
      cursor?: { eventSeq: number; epochId: string },
    ): Promise<string> {
      return control.openEvents(this, signal, handlers, cursor);
    }
  }

  return { ...actual, HubClient: MockHubClient };
});

const RECONNECT_BASE_MS = 1_000;

function snapshot(generatedAtMs: number): GlobalSnapshot {
  return {
    generatedAtMs,
    tasksTruncated: false,
    totalTasks: 0,
    workers: [],
    tasks: [],
  };
}

function space(id: string, name: string): Space {
  return {
    id,
    name,
    createdAtMs: 1,
    updatedAtMs: 1,
  };
}

beforeEach(() => {
  vi.useFakeTimers();
  control.snapshot.mockReset();
  control.settings.mockReset();
  control.updateSettings.mockReset();
  control.round.mockReset();
  control.rounds.mockReset();
  control.activity.mockReset();
  control.spaces.mockReset();
  control.createCapability.mockReset();
  control.deleteCapability.mockReset();
  control.task.mockReset();
  control.tree.mockReset();
  control.openEvents.mockReset();
  streamHandlers = null;

  control.settings.mockResolvedValue({ requireWorkerApproval: false });
  control.spaces.mockResolvedValue({
    spaces: [space("general", "General")],
  });
  control.task.mockImplementation(async (_client: unknown, taskId: string) => ({
    task: makeTaskRecord(taskId),
    related: [],
    relatedTruncated: false,
  }));
  control.tree.mockImplementation(async (_client: unknown, rootTaskId: string) => ({
    rootTaskId,
    tasks: [],
    related: [],
    relatedTruncated: false,
    truncated: false,
  }));
  control.openEvents.mockImplementation(
    (
      _client: unknown,

      signal: AbortSignal,
      handlers: StreamHandlers,
    ) =>
      new Promise<string>((resolve) => {
        streamHandlers = handlers;
        resolveOpenOutcome = resolve;
        handlers.onOpen?.();
        if (signal.aborted) {
          resolve("aborted");
          return;
        }
        signal.addEventListener("abort", () => resolve("aborted"), { once: true });
      }),
  );
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function connect(result: { current: ReturnType<typeof useHub> }): Promise<void> {
  control.snapshot.mockResolvedValueOnce(snapshot(1));
  await act(async () => {
    const connected = await result.current.restore();
    expect(connected).toBe(true);
  });
  expect(result.current.connection).toBe("connected");
}

describe("useHub Snapshot refresh recovery", () => {
  it.each(["snapshot", "settings"] as const)("times out stalled %s reads during restore and allows retry", async (stage) => {
    control.snapshot.mockResolvedValue(snapshot(1));
    control[stage].mockImplementationOnce(() => new Promise(() => {}));
    const { result } = renderHook(() => useHub());
    await act(() => vi.advanceTimersByTimeAsync(9_999));
    expect(result.current.restoring).toBe(true);
    await act(() => vi.advanceTimersByTimeAsync(1));
    expect(result.current.restoring).toBe(false);
    expect(result.current.restoreFailed).toBe(true);
    expect(control[stage].mock.calls[0][1].aborted).toBe(true);
    expect(result.current.session).toBeNull();
    expect(control.openEvents).toHaveBeenCalledTimes(1);
    await connect(result);
    expect(result.current.restoreFailed).toBe(false);
  });

  it("does not carry a restore failure into a new sign-in attempt", async () => {
    control.snapshot.mockRejectedValueOnce(new Error("Snapshot unavailable"));
    const { result } = renderHook(() => useHub());
    await act(async () => {});
    expect(result.current.restoreFailed).toBe(true);
    act(() => result.current.showSignIn());
    expect(result.current.restoreFailed).toBe(false);
    expect(result.current.error).toBeNull();
    expect(result.current.session).toBeNull();
  });

  it("keeps the replacement session when an old capability write returns 401", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    const pending = deferred<never>();
    control.createCapability.mockReturnValueOnce(pending.promise);
    const write = result.current.capabilities.create({ name: "build", description: "Build" });
    await connect(result);

    const denied = new HubApiError(401, "Unauthorized", "previous session");
    await act(async () => {
      pending.reject(denied);
      await expect(write).rejects.toBe(denied);
    });
    expect(result.current.session).not.toBeNull();
    expect(result.current.connection).toBe("connected");
  });

  it("propagates a capability conflict without signing out the operator", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    const conflict = new HubApiError(409, "CapabilityInUse", "still required");
    control.deleteCapability.mockRejectedValueOnce(conflict);
    await act(async () => {
      await expect(result.current.capabilities.remove("build")).rejects.toBe(conflict);
    });
    expect(result.current.session).not.toBeNull();
    expect(result.current.connection).toBe("connected");
  });

  it("clears the active session when a capability removal returns 401", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    const denied = new HubApiError(401, "Unauthorized", "current session");
    control.deleteCapability.mockRejectedValueOnce(denied);
    await act(async () => {
      await expect(result.current.capabilities.remove("build")).rejects.toBe(denied);
    });
    expect(result.current.session).toBeNull();
    expect(result.current.snapshot).toBeNull();
    expect(result.current.connection).toBe("disconnected");
    await expect(result.current.capabilities.remove("build")).rejects.toThrow("Not connected");
    expect(control.deleteCapability).toHaveBeenCalledTimes(1);
  });

  it("surfaces a Space catalog read failure without ending the session", async () => {
    control.spaces.mockRejectedValueOnce(
      new HubApiError(503, "ServiceUnavailable", "catalog temporarily unavailable"),
    );
    const { result } = renderHook(() => useHub());
    await connect(result);

    expect(result.current.session).not.toBeNull();
    expect(result.current.spaces).toBeNull();
    expect(result.current.spacesError).toContain("catalog temporarily unavailable");
    const previous = result.current.snapshot;
    await act(() => result.current.reloadSpaces());
    expect(result.current.spacesError).toBeNull();
    expect(result.current.spaces).not.toBeNull();
    expect(result.current.snapshot).toBe(previous);
    expect(control.spaces).toHaveBeenCalledTimes(2);
  });

  it("loads the Space catalog after login and reloads it on a stream resync", async () => {
    control.spaces.mockResolvedValueOnce({
      spaces: [space("general", "General"), space("empty", "Empty")],
    });
    const { result } = renderHook(() => useHub());
    await connect(result);

    expect(control.spaces).toHaveBeenCalledTimes(1);
    expect(result.current.spaces?.map((entry) => entry.id)).toEqual([
      "general",
      "empty",
    ]);

    control.spaces.mockResolvedValueOnce({
      spaces: [
        space("general", "General"),
        space("empty", "Empty"),
        space("ops", "Operations"),
      ],
    });
    control.snapshot.mockResolvedValue(snapshot(2));
    act(() => {
      streamHandlers?.onEvent({ ...envelope(1, "inbox.changed"), payload: {} });
    });
    await act(async () => {
      resolveOpenOutcome("disconnected");
      await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS);
    });
    // A short reconnect reconciles the Snapshot but keeps the catalog until resyncRequired.
    expect(control.spaces).toHaveBeenCalledTimes(1);

    await act(async () => {
      streamHandlers?.onEvent({
        ...envelope(99, "resyncRequired"),
        payload: { resyncRequired: true, reason: "evicted" },
      });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(control.spaces).toHaveBeenCalledTimes(2);
    expect(result.current.spaces?.map((entry) => entry.id)).toContain("ops");
  });

  it("keeps a single authenticated stream during projection and drawer changes", async () => {
    const hook = renderHook(() => ({ hub: useHub(), view: useWorkspaceStore() }));
    control.snapshot.mockResolvedValue(snapshot(1));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    const stream = control.openEvents.mock.calls[0][1];
    for (const layout of ["list", "topology", "list"] as const) {
      act(() => hook.result.current.view.setLayoutMode(layout));
      for (const kind of ["chat", "documents", "inbox"] as const) act(() => hook.result.current.view.openOverlay(kind));
    }
    act(() => hook.result.current.view.resetWorkspaceUi());
    expect(control.openEvents).toHaveBeenCalledTimes(1);
    expect(stream.aborted).toBe(false);
    hook.unmount();
    expect(stream.aborted).toBe(true);
  });

  it("reports reconnecting and retries a transient refresh failure", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);

    control.snapshot.mockRejectedValueOnce(
      new HubApiError(503, "ServiceUnavailable", "temporarily unavailable"),
    );
    await act(async () => {
      await result.current.refresh();
    });

    expect(result.current.connection).toBe("reconnecting");
    // The last known Snapshot stays visible rather than being fabricated away.
    expect(result.current.snapshot?.generatedAtMs).toBe(1);

    control.snapshot.mockResolvedValueOnce(snapshot(2));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS);
    });

    expect(result.current.connection).toBe("connected");
    expect(result.current.snapshot?.generatedAtMs).toBe(2);
  });

  it("does not call a restore read live if the stream reopened while it was pending", async () => {
    const initial = deferred<GlobalSnapshot>();
    control.snapshot.mockReturnValueOnce(initial.promise).mockResolvedValueOnce(snapshot(2));
    const { result } = renderHook(() => useHub());
    await act(async () => {});
    await act(async () => resolveOpenOutcome("ended"));
    await act(async () => vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS));
    await act(async () => initial.resolve(snapshot(1)));
    expect(result.current.connection).toBe("reconnecting");
    await act(async () => vi.advanceTimersByTimeAsync(150));
    expect(result.current.snapshot?.generatedAtMs).toBe(2);
    expect(result.current.connection).toBe("connected");
  });

  it("re-reads the Snapshot when the SSE stream reconnects", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);

    control.snapshot.mockResolvedValueOnce(snapshot(2));
    await act(async () => {
      resolveOpenOutcome("disconnected");
      await Promise.resolve();
    });
    expect(result.current.connection).toBe("reconnecting");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS);
    });

    // The reconnect is not "connected" with stale data: it re-reads the Snapshot.
    expect(result.current.snapshot?.generatedAtMs).toBe(2);
    expect(result.current.connection).toBe("connected");
  });

  it("resumes reconnects from the last eventSeq and epoch without a full refresh", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    control.openEvents.mockClear();
    control.snapshot.mockClear();
    control.settings.mockClear();
    control.spaces.mockClear();
    control.snapshot.mockResolvedValue(snapshot(2));

    act(() => {
      streamHandlers?.onEvent({
        ...envelope(7, "inbox.changed"),
        eventSeq: 7,
        epochId: "epoch-a",
        payload: {},
      });
    });
    await act(async () => {
      resolveOpenOutcome("disconnected");
      await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS);
    });

    expect(control.openEvents).toHaveBeenCalledTimes(1);
    expect(control.openEvents.mock.calls[0][3]).toEqual({ eventSeq: 7, epochId: "epoch-a" });
    // The hub-api contract still reconciles visible Snapshot/detail reads on open,
    // but a short disconnect does not reload settings or catalogs.
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.settings).not.toHaveBeenCalled();
    expect(control.spaces).not.toHaveBeenCalled();
    expect(result.current.connection).toBe("connected");
  });

  it("performs a full refresh when reconnecting without a resume cursor", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    const previousRevision = result.current.refreshRevision;
    control.openEvents.mockClear();
    control.snapshot.mockClear();
    control.settings.mockClear();
    control.spaces.mockClear();
    control.snapshot.mockResolvedValue(snapshot(4));
    control.settings.mockResolvedValue({ requireWorkerApproval: true });
    control.spaces.mockResolvedValue({ spaces: [space("general", "General"), space("ops", "Ops")] });

    await act(async () => {
      resolveOpenOutcome("disconnected");
      await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS);
    });

    expect(control.openEvents).toHaveBeenCalledTimes(1);
    expect(control.openEvents.mock.calls[0][3]).toBeUndefined();
    expect(result.current.refreshRevision).toBe(previousRevision + 1);
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.settings).toHaveBeenCalledTimes(1);
    expect(result.current.settings?.requireWorkerApproval).toBe(true);
    expect(control.spaces).toHaveBeenCalledTimes(1);
    expect(result.current.spaces?.map((entry) => entry.id)).toContain("ops");
  });

  it("upgrades a resyncRequired hint to a full refresh", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    const previousRevision = result.current.refreshRevision;
    control.snapshot.mockClear();
    control.settings.mockClear();
    control.spaces.mockClear();
    control.snapshot.mockResolvedValue(snapshot(3));
    control.settings.mockResolvedValue({ requireWorkerApproval: true });
    control.spaces.mockResolvedValue({ spaces: [space("general", "General"), space("ops", "Ops")] });

    await act(async () => {
      streamHandlers?.onEvent({
        ...envelope(12, "resyncRequired"),
        eventSeq: 12,
        epochId: "epoch-b",
        payload: { resyncRequired: true, reason: "epochMismatch" },
      });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(result.current.refreshRevision).toBe(previousRevision + 1);
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.settings).toHaveBeenCalledTimes(1);
    expect(result.current.settings?.requireWorkerApproval).toBe(true);
    expect(control.spaces).toHaveBeenCalledTimes(1);
    expect(result.current.spaces?.map((entry) => entry.id)).toContain("ops");
  });

  it("keeps a rejected token terminal and never retries it", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);

    control.snapshot.mockRejectedValueOnce(
      new HubApiError(401, "Unauthorized", "the token was rejected"),
    );
    await act(async () => {
      await result.current.refresh();
    });

    expect(result.current.session).toBeNull();
    expect(result.current.connection).toBe("disconnected");
    expect(result.current.error).not.toBeNull();

    const reads = control.snapshot.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(control.snapshot.mock.calls.length).toBe(reads);
  });

  it("clears the privileged snapshot when revocation is discovered during resync", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    expect(result.current.snapshot?.generatedAtMs).toBe(1);
    expect(result.current.adminAuthorization).toBe("confirmed");
    const streamSignal = control.openEvents.mock.calls[0][1] as AbortSignal;

    control.snapshot.mockClear().mockRejectedValueOnce(
      new HubApiError(401, "Unauthorized", "the session was revoked"),
    );
    control.settings.mockClear();

    await act(async () => {
      streamHandlers?.onEvent({
        ...envelope(13, "resyncRequired"),
        payload: { resyncRequired: true, reason: "evicted" },
      });
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    // The resync read is rejected before any replacement Snapshot can be
    // applied, and the now-unauthorized stream is not kept active.
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.settings).not.toHaveBeenCalled();
    expect(streamSignal.aborted).toBe(true);
    expect(result.current.session).toBeNull();
    expect(result.current.snapshot).toBeNull();
    expect(result.current.tasks).toEqual([]);
    expect(result.current.workers).toEqual([]);
    expect(result.current.adminAuthorization).toBe("unknown");
    expect(result.current.connection).toBe("disconnected");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(control.snapshot).toHaveBeenCalledTimes(1);
  });

  it("removes Admin-only authority when resync discovers a downgraded session", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    expect(result.current.adminAuthorization).toBe("confirmed");
    expect(result.current.settings).not.toBeNull();

    control.snapshot.mockClear().mockResolvedValueOnce(snapshot(2));
    control.settings.mockClear().mockRejectedValueOnce(
      new HubApiError(403, "Forbidden", "Admin authority is required"),
    );

    await act(async () => {
      streamHandlers?.onEvent({
        ...envelope(14, "resyncRequired"),
        payload: { resyncRequired: true, reason: "epochMismatch" },
      });
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.settings).toHaveBeenCalledTimes(1);
    expect(result.current.snapshot?.generatedAtMs).toBe(2);
    expect(result.current.adminAuthorization).toBe("denied");
    expect(result.current.settings).toBeNull();
  });

  it("backs off instead of looping when the retry also fails", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);

    control.snapshot
      .mockRejectedValueOnce(new HubApiError(503, "ServiceUnavailable", "down"))
      .mockRejectedValueOnce(new HubApiError(503, "ServiceUnavailable", "down"))
      .mockResolvedValue(snapshot(3));

    await act(async () => {
      await result.current.refresh();
    });
    const afterFirstFailure = control.snapshot.mock.calls.length;

    await act(async () => {
      await vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS - 1);
    });
    expect(control.snapshot.mock.calls.length).toBe(afterFirstFailure);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(control.snapshot.mock.calls.length).toBe(afterFirstFailure + 1);

    // The second failure doubles the delay; nothing happens one millisecond early.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS * 2 - 1);
    });
    expect(control.snapshot.mock.calls.length).toBe(afterFirstFailure + 1);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(control.snapshot.mock.calls.length).toBe(afterFirstFailure + 2);
    expect(result.current.connection).toBe("connected");
  });

  it("surfaces a settings read failure without ending the session", async () => {
    const { result } = renderHook(() => useHub());
    control.snapshot.mockResolvedValueOnce(snapshot(1));
    control.settings.mockRejectedValueOnce(
      new HubApiError(503, "ServiceUnavailable", "settings are unavailable"),
    );

    await act(async () => {
      const connected = await result.current.restore();
      expect(connected).toBe(true);
    });

    // A readable Snapshot and unreadable policy settings are distinct results.
    expect(result.current.session).not.toBeNull();
    expect(result.current.settings).toBeNull();
    expect(result.current.settingsError).toContain("settings are unavailable");

    control.snapshot.mockResolvedValueOnce(snapshot(2));
    control.settings.mockResolvedValueOnce({ requireWorkerApproval: true });
    await act(async () => {
      await result.current.refresh();
    });

    expect(result.current.settingsError).toBeNull();
    expect(result.current.settings?.requireWorkerApproval).toBe(true);
  });

  it("ignores a late refresh failure from a replaced session", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);

    let rejectRefresh: (error: unknown) => void = () => undefined;
    control.snapshot.mockImplementationOnce(
      () =>
        new Promise<GlobalSnapshot>((_resolve, reject) => {
          rejectRefresh = reject;
        }),
    );

    let firstRefresh: Promise<void> = Promise.resolve();
    act(() => {
      firstRefresh = result.current.refresh();
    });

    control.snapshot.mockResolvedValueOnce(snapshot(2));
    await act(async () => {
      const connected = await result.current.restore();
      expect(connected).toBe(true);
    });
    expect(result.current.snapshot?.generatedAtMs).toBe(2);

    await act(async () => {
      rejectRefresh(new HubApiError(503, "ServiceUnavailable", "old session failed"));
      await firstRefresh;
    });

    // The replaced session's failure must not degrade the live one or queue a retry.
    expect(result.current.connection).toBe("connected");
    expect(result.current.snapshot?.generatedAtMs).toBe(2);

    const reads = control.snapshot.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(control.snapshot.mock.calls.length).toBe(reads);
  });
});

function envelope(seq: number, kind: HubEventKind): HubStreamEvent {
  return { kind, createdAtMs: seq, payload: { taskId: "task-1" }, eventSeq: seq, epochId: "epoch-1" };
}

async function emitEvent(event: HubStreamEvent): Promise<void> {
  act(() => {
    streamHandlers?.onEvent(event);
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(150);
  });
}

describe("useHub Snapshot freshness", () => {
  it("aborts an in-flight Snapshot when another open arrives before close", async () => {
    control.snapshot.mockResolvedValue(snapshot(1));
    const { result } = renderHook(() => useHub());
    await act(async () => {});
    const pending = deferred<GlobalSnapshot>();
    control.snapshot.mockReturnValueOnce(pending.promise);
    act(() => { void result.current.refresh(); });
    const signal = control.snapshot.mock.lastCall![1];
    expect(signal.aborted).toBe(false);
    act(() => streamHandlers?.onOpen?.());
    expect(signal.aborted).toBe(true);
    await act(async () => pending.resolve(snapshot(2)));
    expect(result.current.snapshot?.generatedAtMs).toBe(1);
  });

  it("waits for an authenticated subscription and preserves hints during initial load", async () => {
    let open: () => void = () => undefined;
    control.openEvents.mockImplementationOnce((_client, _signal, handlers) => {
      open = handlers.onOpen;
      streamHandlers = handlers;
      return new Promise(() => {});
    });
    const initial = deferred<GlobalSnapshot>();
    control.snapshot.mockReturnValueOnce(initial.promise).mockResolvedValue(snapshot(2));
    const { result } = renderHook(() => useHub());
    expect(control.snapshot).not.toHaveBeenCalled();
    await act(async () => open());
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    await emitEvent(envelope(1, "task.created"));
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    await act(async () => initial.resolve(snapshot(1)));
    await act(async () => vi.advanceTimersByTimeAsync(150));
    expect(result.current.snapshot?.generatedAtMs).toBe(2);
    expect(control.snapshot).toHaveBeenCalledTimes(2);
  });

  it("times out an unopened stream and never starts an unauthenticated read", async () => {
    control.openEvents.mockImplementationOnce(() => new Promise(() => {}));
    const { result } = renderHook(() => useHub());
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(control.openEvents.mock.calls[0][1].aborted).toBe(true);
    expect(control.snapshot).not.toHaveBeenCalled();
    expect(result.current.restoreFailed).toBe(true);
    await connect(result);
  });

  it("ends a rejected subscription without reading the Snapshot", async () => {
    control.openEvents.mockResolvedValueOnce("unauthorized");
    const { result } = renderHook(() => useHub());
    await act(async () => {});
    expect(control.snapshot).not.toHaveBeenCalled();
    expect(result.current.restoring).toBe(false);
    expect(result.current.restoreFailed).toBe(false);
    expect(result.current.session).toBeNull();
  });

  it("coalesces a reconnect during a read and refreshes visible resources on return", async () => {
    const loaded = { ...snapshot(1), tasks: [makeSnapshot("task-1")], totalTasks: 1 };
    control.snapshot.mockResolvedValueOnce(loaded);
    const { result } = renderHook(() => useHub());
    await act(async () => {});
    await act(async () => result.current.selectTask("task-1"));
    const older = deferred<GlobalSnapshot>();
    const resumed = deferred<GlobalSnapshot>();
    control.snapshot.mockClear().mockReturnValueOnce(older.promise).mockReturnValueOnce(resumed.promise)
      .mockResolvedValue(snapshot(9));
    let done!: Promise<void>;
    act(() => { done = result.current.refresh(); });
    await act(async () => resolveOpenOutcome("ended"));
    expect(control.snapshot.mock.calls[0][1].aborted).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(RECONNECT_BASE_MS));
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    // Even a transport that finishes the old empty read after abort must not
    // unmount the canvas or enable writes while the new Snapshot is pending.
    await act(async () => older.resolve(snapshot(2)));
    expect(control.snapshot).toHaveBeenCalledTimes(2);
    expect(result.current.snapshot).toBe(loaded);
    expect(result.current.selectedTask?.id).toBe("task-1");
    expect(result.current.connection).toBe("reconnecting");
    await act(async () => { resumed.resolve({ ...loaded, generatedAtMs: 9 }); await done; });
    expect(result.current.snapshot?.generatedAtMs).toBe(9);
    expect(result.current.connection).toBe("connected");
    const revision = result.current.refreshRevision;
    const activityRevision = result.current.activityHint?.revision;
    control.tree.mockClear();
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
    expect(result.current.refreshRevision).toBe(revision + 1);
    expect(result.current.activityHint?.revision).not.toBe(activityRevision);
    expect(control.tree).toHaveBeenCalledTimes(1);
  });
});

describe("useHub SSE invalidation scope", () => {
  it("coalesces same-seq tool corrections without rereading other cards or unchanged Rounds", async () => {
    const tasks = ["task-1", "task-2"].map(id => makeSnapshot(id, {
      status: "running", activityCount: 1, rounds: emptyRoundStats({ observed: 1, current: 1 }),
    }));
    control.snapshot.mockImplementation(async () => ({ ...snapshot(1), tasks: [...tasks], totalTasks: 2 }));
    control.rounds.mockImplementation(async taskId => ({ rounds: [{ taskId, number: 1 }], nextAfter: null }));
    let complete = false;
    control.activity.mockImplementation(async taskId => ({
      taskId, items: [{ seq: 5, receivedAtMs: 10, kind: "toolCall",
        data: { name: "Read", status: complete ? "completed" : "running", isError: complete } }],
      nextSeq: null, truncated: false,
    }));
    const { result } = renderHook(() => {
      const hub = useHub();
      return useObservations(hub.clientRef.current, hub.tasks, 0, hub.connection === "connected");
    });
    await act(async () => {});
    await act(() => vi.advanceTimersByTimeAsync(100));
    expect(result.current.get("task-1")?.tools?.[0].status).toBe("running");
    complete = true;
    control.activity.mockClear();
    control.rounds.mockClear();
    act(() => {
      streamHandlers?.onEvent(envelope(10, "task.activity"));
      streamHandlers?.onEvent(envelope(11, "task.activity"));
    });
    await act(() => vi.advanceTimersByTimeAsync(150));
    await act(() => vi.advanceTimersByTimeAsync(100));
    expect(result.current.get("task-1")?.toolErrors).toEqual(new Set([5]));
    expect(result.current.get("task-1")?.tools?.[0].status).toBe("completed");
    expect(control.activity.mock.calls.map(([id]) => id)).toEqual(["task-1"]);
    expect(control.rounds).not.toHaveBeenCalled();
  });

  it("refreshes selected Round data on lifecycle corrections without a changed Task timestamp or count", async () => {
    const task = makeTaskRecord("task-1", { rounds: emptyRoundStats({ observed: 1, settled: 1 }) });
    control.task.mockResolvedValue({ task });
    const round = { taskId: task.id, number: 1, hasResult: false, result: null };
    const corrected = { ...round, hasResult: true, result: "corrected" };
    control.round.mockResolvedValueOnce(round).mockResolvedValue(corrected);
    control.rounds.mockResolvedValueOnce({ rounds: [round], nextAfter: null })
      .mockResolvedValue({ rounds: [corrected], nextAfter: null });
    const { result } = renderHook(() => {
      const hub = useHub();
      const history = useTaskRoundHistory(hub.selectedTask, hub.clientRef);
      const detail = useRoundDetail({ taskId: hub.selectedTask?.id ?? null, number: 1,
        clientRef: hub.clientRef, revision: hub.selectedTask?.updatedAtMs });
      return { ...hub, history, detail };
    });
    await connect(result);
    await act(() => result.current.selectTask(task.id));
    expect(result.current.detail.detail?.result).toBeNull();
    control.snapshot.mockResolvedValue(snapshot(2));
    await emitEvent({ ...envelope(1, "task.lifecycle"), payload: { taskId: "other", roundNumber: 1 } });
    expect(control.round).toHaveBeenCalledTimes(1);
    await emitEvent({ ...envelope(2, "task.lifecycle"), payload: { taskId: task.id, roundNumber: 1 } });
    expect(result.current.detail.detail?.result).toBe("corrected");
    expect(result.current.history.rounds[0].hasResult).toBe(true);
    control.round.mockResolvedValue({ ...corrected, result: "after gap" });
    await act(() => result.current.refresh());
    expect(result.current.detail.detail?.result).toBe("after gap");
  });

  it("keeps a confirmed settings write when a prior GET arrives late and reconciliation fails", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    const old = deferred<SecurityTrustSettings>();
    control.settings.mockReturnValueOnce(old.promise).mockRejectedValueOnce(new Error("offline"));
    control.snapshot.mockResolvedValue(snapshot(2));
    control.updateSettings.mockResolvedValue({ requireWorkerApproval: true });
    await emitEvent(envelope(1, "settings.security_trust"));
    await act(async () => { await result.current.updateSecurityTrust({ requireWorkerApproval: true }); });
    expect(result.current.settings?.requireWorkerApproval).toBe(true);
    await act(async () => old.resolve({ requireWorkerApproval: false }));
    expect(result.current.settingsError).toBe("offline");
    expect(result.current.settings?.requireWorkerApproval).toBe(true);
  });

  async function selectTaskForHints(): Promise<void> {
    const { result } = renderHook(() => useHub());
    await connect(result);
    await act(async () => {
      await result.current.selectTask("task-1");
    });
    control.snapshot.mockResolvedValue(snapshot(10));
  }

  it("invalidates only the shared Inbox on an empty message hint", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    await act(() => result.current.selectTask("task-1"));
    const previous = result.current.inboxRevision;
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();
    control.settings.mockClear();
    await emitEvent({ ...envelope(42, "inbox.changed"), payload: {} });
    expect(result.current.inboxRevision).toBe(previous + 1);
    expect(control.snapshot).not.toHaveBeenCalled();
    expect(control.task).not.toHaveBeenCalled();
    expect(control.tree).not.toHaveBeenCalled();
    expect(control.settings).not.toHaveBeenCalled();
  });

  it("reads the selected record but not the tree for an Activity-only hint", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();
    control.settings.mockClear();

    await emitEvent(envelope(2, "task.activity"));

    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.task).toHaveBeenCalledTimes(1);
    expect(control.tree).not.toHaveBeenCalled();
    // Settings are not part of every refresh.
    expect(control.settings).not.toHaveBeenCalled();
  });

  it("re-reads Security & Trust without reading the Snapshot", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    control.snapshot.mockResolvedValue(snapshot(10));
    control.snapshot.mockClear();
    control.settings.mockClear();

    await emitEvent(envelope(2, "settings.security_trust"));

    // Another Admin's policy change is a settings-only invalidation.
    expect(control.settings).toHaveBeenCalledTimes(1);
    expect(control.snapshot).not.toHaveBeenCalled();
    expect(control.task).not.toHaveBeenCalled();
  });

  it("does not read the selected Task for a Worker-only invalidation", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();

    await emitEvent(envelope(3, "worker.updated"));

    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.task).not.toHaveBeenCalled();
    expect(control.tree).not.toHaveBeenCalled();
  });

  it("coalesces a burst of detail hints into one selected read", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();

    act(() => {
      streamHandlers?.onEvent(envelope(4, "task.activity"));
      streamHandlers?.onEvent(envelope(5, "task.activity"));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });

    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.task).toHaveBeenCalledTimes(1);
    expect(control.tree).not.toHaveBeenCalled();
  });

  it("keeps the first hint's deadline under sustained hints", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();

    act(() => {
      streamHandlers?.onEvent(envelope(50, "task.activity"));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(control.task).not.toHaveBeenCalled();

    act(() => {
      streamHandlers?.onEvent(envelope(51, "task.activity"));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });

    // The second hint merged into the pending read instead of moving its deadline.
    expect(control.task).toHaveBeenCalledTimes(1);

    act(() => {
      streamHandlers?.onEvent(envelope(52, "task.activity"));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    expect(control.task).toHaveBeenCalledTimes(2);
  });

  it("coalesces another Task's Activity burst into at most one Snapshot refresh per second", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();

    for (let index = 0; index < 25; index += 1) {
      act(() => {
        streamHandlers?.onEvent({
          ...envelope(100 + index, "task.activity"),
          payload: { taskId: "task-2" },
        });
      });
      await act(() => vi.advanceTimersByTimeAsync(100));
    }

    // The first burst refreshes at 150 ms, then at most once per second.
    expect(control.snapshot).toHaveBeenCalledTimes(3);
    expect(control.task).not.toHaveBeenCalled();

    // The final burst still gets a trailing read so its count settles.
    await act(() => vi.advanceTimersByTimeAsync(1_000));
    expect(control.snapshot).toHaveBeenCalledTimes(4);
    expect(control.task).not.toHaveBeenCalled();
  });

  it("keeps the selected Task's Activity prompt inside a background throttle window", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();

    await emitEvent({ ...envelope(20, "task.activity"), payload: { taskId: "task-2" } });
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    control.snapshot.mockClear();
    control.task.mockClear();

    act(() => {
      streamHandlers?.onEvent(envelope(21, "task.activity"));
    });
    await act(() => vi.advanceTimersByTimeAsync(150));

    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.task).toHaveBeenCalledTimes(1);
  });

  it("keeps lifecycle and terminal transitions prompt inside a background throttle window", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();

    await emitEvent({ ...envelope(30, "task.activity"), payload: { taskId: "task-2" } });
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();

    act(() => {
      streamHandlers?.onEvent({
        ...envelope(31, "task.lifecycle"),
        payload: { taskId: "task-2", roundNumber: 1 },
      });
    });
    await act(() => vi.advanceTimersByTimeAsync(150));
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.task).not.toHaveBeenCalled();

    control.snapshot.mockClear();
    act(() => {
      streamHandlers?.onEvent({ ...envelope(32, "task.finished"), payload: { taskId: "task-2" } });
    });
    await act(() => vi.advanceTimersByTimeAsync(150));
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.task).toHaveBeenCalledTimes(1);
    expect(control.tree).toHaveBeenCalledTimes(1);
  });

  it("skips a detail hint for another known Task and reads without an ID", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();
    control.tree.mockClear();

    await emitEvent({ ...envelope(60, "task.activity"), payload: { taskId: "task-2" } });
    expect(control.task).not.toHaveBeenCalled();

    await emitEvent({ ...envelope(61, "task.deliverable"), payload: { taskId: "task-2" } });
    expect(control.task).not.toHaveBeenCalled();

    // An unknown Task ID keeps the conservative selected read.
    await emitEvent({ ...envelope(62, "task.activity"), payload: {} });
    expect(control.task).toHaveBeenCalledTimes(1);

    await emitEvent(envelope(63, "task.activity"));
    expect(control.task).toHaveBeenCalledTimes(2);
  });

  it("only invalidates the visible archive and never downloads files on a hint", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    await act(async () => result.current.selectTask("task-1"));
    control.task.mockClear();
    await emitEvent({ ...envelope(2, "task.archive"), payload: { taskId: "task-2" } });
    expect(result.current.archiveRevision).toBe(0);
    expect(control.task).not.toHaveBeenCalled();
    await emitEvent(envelope(3, "task.archive"));
    expect(result.current.archiveRevision).toBe(1);
    expect(control.task).toHaveBeenCalledTimes(1);
  });

  it("reads the Snapshot and the selected detail for a Progress hint", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();

    await act(async () => {
      streamHandlers?.onEvent(envelope(15, "task.progress"));
      await vi.advanceTimersByTimeAsync(150);
    });

    // Snapshot summaries carry derived Round stats for the Board/List; the
    // selected record read keeps the Inspector current.
    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.task).toHaveBeenCalledTimes(1);
  });

  it("keeps a merged Worker Snapshot refresh when a detail hint arrives first", async () => {
    await selectTaskForHints();
    control.snapshot.mockClear();
    control.task.mockClear();

    await act(async () => {
      streamHandlers?.onEvent(envelope(11, "task.activity"));
      // Worker news needs a Snapshot read; the wider intent must not lose it.
      streamHandlers?.onEvent(envelope(12, "worker.approved"));
      await vi.advanceTimersByTimeAsync(150);
    });

    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.task).toHaveBeenCalledTimes(1);
  });

  it("keeps a merged Worker Snapshot refresh when a settings hint arrives first", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    control.snapshot.mockResolvedValue(snapshot(10));
    control.snapshot.mockClear();
    control.settings.mockClear();

    await act(async () => {
      streamHandlers?.onEvent(envelope(13, "settings.security_trust"));
      streamHandlers?.onEvent(envelope(14, "worker.approved"));
      await vi.advanceTimersByTimeAsync(150);
    });

    expect(control.snapshot).toHaveBeenCalledTimes(1);
    expect(control.settings).toHaveBeenCalledTimes(1);
  });

  it("asks for the full selected read when a lifecycle hint arrives", async () => {
    await selectTaskForHints();
    control.task.mockClear();
    control.tree.mockClear();

    await emitEvent(envelope(6, "task.created"));

    expect(control.task).toHaveBeenCalledTimes(1);
    expect(control.tree).toHaveBeenCalledTimes(1);
  });

  it("refreshes the selected Tree for task.updated so relationships are not stale", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    await act(async () => {
      await result.current.selectTask("task-1");
    });

    const updated = makeTaskRecord("task-1");
    updated.task.dependencies = [{ taskId: "dep-2", condition: "finished" }];
    control.tree.mockResolvedValueOnce({
      rootTaskId: "task-1",
      tasks: [updated],
      related: [],
      relatedTruncated: false,
      truncated: false,
    });
    control.snapshot.mockResolvedValue(snapshot(10));
    control.task.mockClear();
    control.tree.mockClear();

    await emitEvent(envelope(7, "task.updated"));

    // A Task Definition edit can change dependencies/spaceId/title, which
    // the selected Tree projects. A detail-only refresh would leave it stale.
    expect(control.task).toHaveBeenCalledTimes(1);
    expect(control.tree).toHaveBeenCalledTimes(1);
    expect(result.current.selectedTree?.tasks[0]?.task.dependencies.some((dependency) => dependency.taskId === "dep-2")).toBe(true);
  });
});

describe("useHub Admin authority at connect", () => {
  it("confirms Admin authority when the Admin-only settings read succeeds", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    expect(result.current.adminAuthorization).toBe("confirmed");
  });

  it("keeps an Owner session read-only when the settings read is explicitly 403", async () => {
    control.snapshot.mockResolvedValueOnce(snapshot(1));
    control.settings.mockRejectedValueOnce(
      new HubApiError(403, "Forbidden", "Admin token required"),
    );
    const { result } = renderHook(() => useHub());
    // The mount restores from the cookie on its own; a rejected Admin-only read is
    // the only evidence that this principal is not Admin.
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    // A readable Snapshot establishes a session; the explicit 403 proves the
    // principal is not Admin, so administration stays unavailable.
    expect(result.current.session).not.toBeNull();
    expect(result.current.adminAuthorization).toBe("denied");
    expect(result.current.settings).toBeNull();
  });

  it("does not promote a session when the settings read fails transiently", async () => {
    control.snapshot.mockResolvedValueOnce(snapshot(1));
    control.settings.mockRejectedValueOnce(
      new HubApiError(503, "ServiceUnavailable", "settings are unavailable"),
    );
    const { result } = renderHook(() => useHub());
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(result.current.session).not.toBeNull();
    expect(result.current.adminAuthorization).toBe("unknown");
  });
});

describe("useHub logout", () => {
  it("keeps the session and reports a retryable failure on a non-2xx response", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(new Response(null, { status: 503 })),
    );

    await act(async () => {
      await result.current.logout();
    });

    expect(result.current.session).not.toBeNull();
    expect(result.current.logoutError).toContain("HTTP 503");
    expect(result.current.logoutError).toContain("retry");
  });

  it("keeps the session and reports a retryable failure when the Hub is unreachable", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    vi.stubGlobal(
      "fetch",
      vi.fn().mockRejectedValue(new TypeError("network down")),
    );

    await act(async () => {
      await result.current.logout();
    });

    expect(result.current.session).not.toBeNull();
    expect(result.current.logoutError).toContain("could not be reached");
  });

  it("clears the session only after the Hub confirms the logout, and can retry", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new TypeError("network down"))
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    vi.stubGlobal("fetch", fetchMock);

    await act(async () => {
      await result.current.logout();
    });
    expect(result.current.session).not.toBeNull();
    expect(result.current.logoutError).not.toBeNull();

    await act(async () => {
      await result.current.logout();
    });
    expect(result.current.session).toBeNull();
    expect(result.current.logoutError).toBeNull();
  });

  it("issues exactly one request for overlapping sign-out calls", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    let resolveLogout: (response: Response) => void = () => undefined;
    const fetchMock = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          resolveLogout = resolve;
        }),
    );
    vi.stubGlobal("fetch", fetchMock);

    let first: Promise<void> = Promise.resolve();
    let second: Promise<void> = Promise.resolve();
    await act(async () => {
      first = result.current.logout();
      second = result.current.logout();
      await Promise.resolve();
    });
    // Both calls share one in-flight request.
    expect(fetchMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveLogout(new Response(null, { status: 204 }));
      await Promise.all([first, second]);
    });
    // A late, already-settled extra call is still a no-op until the guard releases.
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(result.current.session).toBeNull();
  });

  it("exposes a pending state only while the request is outstanding", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    let resolveLogout: (response: Response) => void = () => undefined;
    vi.stubGlobal(
      "fetch",
      vi.fn(
        () =>
          new Promise<Response>((resolve) => {
            resolveLogout = resolve;
          }),
      ),
    );

    let pending: Promise<void> = Promise.resolve();
    await act(async () => {
      pending = result.current.logout();
      await Promise.resolve();
    });
    expect(result.current.logoutPending).toBe(true);

    await act(async () => {
      resolveLogout(new Response(null, { status: 503 }));
      await pending;
    });
    // The failure keeps the workspace mounted and the action re-enabled for a retry.
    expect(result.current.logoutPending).toBe(false);
    expect(result.current.session).not.toBeNull();
    expect(result.current.logoutError).toContain("HTTP 503");
  });

  it("leaves no stale error after a failed attempt followed by a successful retry", async () => {
    const { result } = renderHook(() => useHub());
    await connect(result);
    let resolveFirst: (response: Response) => void = () => undefined;
    let resolveSecond: (response: Response) => void = () => undefined;
    const fetchMock = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise<Response>((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockImplementationOnce(
        () =>
          new Promise<Response>((resolve) => {
            resolveSecond = resolve;
          }),
      );
    vi.stubGlobal("fetch", fetchMock);

    let first: Promise<void> = Promise.resolve();
    await act(async () => {
      first = result.current.logout();
      await Promise.resolve();
    });
    // The first attempt fails and publishes a retryable error. Only the request that actually
    // ran can set the outcome, because the in-flight guard serializes the two attempts.
    await act(async () => {
      resolveFirst(new Response(null, { status: 500 }));
      await first;
    });
    expect(result.current.logoutError).toContain("HTTP 500");
    expect(fetchMock).toHaveBeenCalledTimes(1);

    let second: Promise<void> = Promise.resolve();
    await act(async () => {
      second = result.current.logout();
      await Promise.resolve();
    });
    await act(async () => {
      resolveSecond(new Response(null, { status: 204 }));
      await second;
    });

    // The successful retry clears both the session and the earlier error.
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(result.current.session).toBeNull();
    expect(result.current.logoutError).toBeNull();
    expect(result.current.logoutPending).toBe(false);
  });
});

it("publishes the latest selected Activity hint once per debounce window and drops abandoned hints", async () => {
  const { result } = renderHook(() => useHub());
  await connect(result);
  control.snapshot.mockResolvedValue(snapshot(2));
  await act(() => result.current.selectTask("task-1"));
  const before = result.current.activityHint;
  act(() => streamHandlers?.onEvent(envelope(1, "task.activity")));
  await act(() => vi.advanceTimersByTimeAsync(100));
  act(() => {
    streamHandlers?.onEvent(envelope(2, "task.activity"));
    streamHandlers?.onEvent({ ...envelope(3, "task.activity"), payload: { taskId: "task-2" } });
  });
  expect(result.current.activityHint).toBe(before);
  await act(() => vi.advanceTimersByTimeAsync(50));
  const latest = result.current.activityHint;
  expect(latest).toMatchObject({ taskId: "task-1", createdAtMs: 2 });
  act(() => streamHandlers?.onEvent(envelope(4, "task.activity")));
  await act(() => result.current.selectTask("task-2"));
  await act(() => vi.advanceTimersByTimeAsync(150));
  expect(result.current.activityHint).toBe(latest);
});

describe("useHub restore cleanup", () => {
  it("clears the restore timeout and abort listener when unmounted during a stalled restore", async () => {
    control.snapshot.mockImplementation(() => new Promise(() => {}));
    const view = renderHook(() => useHub());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(control.openEvents).toHaveBeenCalledTimes(1);
    const signal = control.openEvents.mock.calls[0][1] as AbortSignal;
    expect(signal.aborted).toBe(false);
    expect(vi.getTimerCount()).toBe(1);
    view.unmount();
    expect(signal.aborted).toBe(true);
    await act(async () => { await Promise.resolve(); });
    expect(vi.getTimerCount()).toBe(0);
  });
});
