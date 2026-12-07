/** Live control hook: polling lifecycle, fresh IDs, and deliberate retry. */

import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { TaskControlReply } from "../api/types";
import { createControlRequestId, TASK_CONTROL_POLL_MS, useTaskControl } from "./useTaskControl";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function statusReply(): TaskControlReply {
  return {
    taskId: "task-live",
    requestId: "hub_status",
    operation: "status",
    outcome: "accepted",
    state: {
      capabilities: { pause: true, resume: true, steer: true, followUp: true, pauseStopsTools: true },
      condition: "running",
      turnActive: true,
      queuedMessages: 0,
      heldMessages: 0,
    },
  };
}

function fakeClient() {
  const getTaskControl = vi.fn().mockResolvedValue(statusReply());
  const sendTaskControl = vi.fn().mockResolvedValue({
    taskId: "task-live",
    requestId: "req",
    operation: "pause",
    outcome: "accepted",
    state: statusReply().state,
  } satisfies TaskControlReply);
  return {
    client: { getTaskControl, sendTaskControl } as unknown as HubClient,
    getTaskControl,
    sendTaskControl,
  };
}

function setVisibility(value: "visible" | "hidden") {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    get: () => value,
  });
}

describe("useTaskControl", () => {
  it("reads immediately, then polls only while active", async () => {
    vi.useFakeTimers();
    const fake = fakeClient();
    const clientRef = { current: fake.client };
    const { result, rerender } = renderHook(
      ({ active }: { active: boolean }) =>
        useTaskControl({ taskId: "task-live", active, clientRef }),
      { initialProps: { active: true } },
    );

    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(fake.getTaskControl).toHaveBeenCalledTimes(1);
    expect(result.current.status?.outcome).toBe("accepted");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(TASK_CONTROL_POLL_MS * 2);
    });
    expect(fake.getTaskControl).toHaveBeenCalledTimes(3);

    rerender({ active: false });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(TASK_CONTROL_POLL_MS * 3);
    });
    expect(fake.getTaskControl).toHaveBeenCalledTimes(3);
  });

  it("skips polls while the page is hidden and reads again when visible", async () => {
    vi.useFakeTimers();
    const fake = fakeClient();
    const clientRef = { current: fake.client };
    renderHook(() => useTaskControl({ taskId: "task-live", active: true, clientRef }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(fake.getTaskControl).toHaveBeenCalledTimes(1);

    setVisibility("hidden");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(TASK_CONTROL_POLL_MS * 2);
    });
    expect(fake.getTaskControl).toHaveBeenCalledTimes(1);

    setVisibility("visible");
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(fake.getTaskControl).toHaveBeenCalledTimes(2);
    setVisibility("visible");
  });

  it("never reads when the Task is not live", async () => {
    vi.useFakeTimers();
    const fake = fakeClient();
    renderHook(() =>
      useTaskControl({ taskId: "task-live", active: false, clientRef: { current: fake.client } }),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(TASK_CONTROL_POLL_MS * 3);
    });
    expect(fake.getTaskControl).not.toHaveBeenCalled();
  });

  it("generates a fresh valid ID per action and retries the same request only on demand", async () => {
    const fake = fakeClient();
    const uncertain = {
      taskId: "task-live",
      requestId: "req",
      operation: "pause",
      outcome: "uncertain",
      reason: "replyTimeout",
    } satisfies TaskControlReply;
    fake.sendTaskControl.mockResolvedValueOnce(uncertain).mockResolvedValueOnce(uncertain);
    const clientRef = { current: fake.client };
    const { result } = renderHook(() =>
      useTaskControl({ taskId: "task-live", active: true, clientRef }),
    );

    let sent: boolean | undefined;
    await act(async () => {
      sent = await result.current.pause();
    });
    expect(sent).toBe(false);
    expect(fake.sendTaskControl).toHaveBeenCalledTimes(1);
    const first = fake.sendTaskControl.mock.calls[0][1];
    expect(first).toMatchObject({ operation: "pause" });
    expect(first.requestId).toMatch(/^[A-Za-z0-9_-]{1,64}$/);
    expect(result.current.retryable).toBe(true);

    // Never automatic: the count stays at one until the operator asks.
    await act(async () => {
      await Promise.resolve();
    });
    expect(fake.sendTaskControl).toHaveBeenCalledTimes(1);

    await act(async () => {
      await result.current.retryUncertain();
    });
    expect(fake.sendTaskControl).toHaveBeenCalledTimes(2);
    expect(fake.sendTaskControl.mock.calls[1][1]).toEqual(first);

    await act(async () => {
      await result.current.pause();
    });
    expect(fake.sendTaskControl.mock.calls[2][1].requestId).not.toBe(first.requestId);
  });
});

describe("createControlRequestId", () => {
  it("keeps the exact request after an ambiguous transport failure", async () => {
    const fake = fakeClient();
    fake.sendTaskControl.mockRejectedValue(new HubApiError(0, "Network", "failed to fetch"));
    const clientRef = { current: fake.client };
    const { result } = renderHook(() =>
      useTaskControl({ taskId: "task-live", active: true, clientRef }),
    );
    await waitFor(() => expect(result.current.status).not.toBeNull());

    let sent: boolean | undefined;
    await act(async () => {
      sent = await result.current.append("Keep this text", "followUp");
    });
    expect(sent).toBe(false);
    expect(result.current.error).toBeNull();
    expect(result.current.answer?.reply.outcome).toBe("uncertain");
    expect(result.current.retryable).toBe(true);
    const firstId = result.current.answer?.request.requestId;

    await act(async () => {
      await result.current.retryUncertain();
    });
    const retried = fake.sendTaskControl.mock.calls.at(-1)?.[1];
    expect(retried).toMatchObject({
      requestId: firstId,
      operation: "append",
      message: "Keep this text",
    });
  });

  it("resolves true only for a definitive Hub answer", async () => {
    const fake = fakeClient();
    const clientRef = { current: fake.client };
    const { result } = renderHook(() =>
      useTaskControl({ taskId: "task-live", active: true, clientRef }),
    );

    let accepted: boolean | undefined;
    await act(async () => {
      accepted = await result.current.pause();
    });
    expect(accepted).toBe(true);

    fake.sendTaskControl.mockResolvedValueOnce({
      taskId: "task-live",
      requestId: "req",
      operation: "pause",
      outcome: "rejected",
      reason: "notPaused",
    } satisfies TaskControlReply);
    let rejected: boolean | undefined;
    await act(async () => {
      rejected = await result.current.pause();
    });
    expect(rejected).toBe(true);
    expect(result.current.answer?.reply.outcome).toBe("rejected");
    expect(result.current.retryable).toBe(false);
  });

  it("never sends an action while the live control is inactive", async () => {
    const fake = fakeClient();
    const clientRef = { current: fake.client };
    const { result } = renderHook(() =>
      useTaskControl({ taskId: "task-live", active: false, clientRef }),
    );
    let sent: boolean | undefined;
    await act(async () => {
      sent = await result.current.pause();
    });
    expect(sent).toBe(false);
    expect(fake.sendTaskControl).not.toHaveBeenCalled();
    expect(result.current.answer).toBeNull();
  });

  it("stays within the wire alphabet and length even with unusual UUIDs", () => {
    vi.stubGlobal("crypto", {
      randomUUID: () => "0f8fad5b-d9cb-469f-a165-70867728950e?*.bad/characters",
    });
    const id = createControlRequestId();
    expect(id).toMatch(/^[A-Za-z0-9_-]{1,64}$/);
    expect(id).not.toContain("?");
  });
});
