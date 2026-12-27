import { afterEach, describe, expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import type { HubStreamEvent } from "../api/types";
import { runEventLoop } from "./eventStream";

afterEach(() => {
  vi.useRealTimers();
});

function eventClient(outcomes: string[]) {
  const openEvents = vi.fn(
    async (
      _signal: AbortSignal,
      handlers: { onOpen?: () => void; onEvent: (event: HubStreamEvent) => void },
    ) => {
      handlers.onOpen?.();
      return outcomes.shift() ?? "aborted";
    },
  );
  return { client: { openEvents } as unknown as HubClient, openEvents };
}

describe("runEventLoop reconnect backoff", () => {
  it("does not reset backoff for open-then-close flapping", async () => {
    vi.useFakeTimers();
    const controller = new AbortController();
    const { client, openEvents } = eventClient([
      "disconnected",
      "disconnected",
      "disconnected",
      "aborted",
    ]);
    const setConnection = vi.fn();
    const loop = runEventLoop({
      client,
      signal: controller.signal,
      isLive: () => !controller.signal.aborted,
      onOpen: vi.fn(),
      onEvent: vi.fn(),
      onUnauthorized: vi.fn(),
      setConnection,
    });

    await Promise.resolve();
    expect(openEvents).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(999);
    expect(openEvents).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    await Promise.resolve();
    expect(openEvents).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1_999);
    expect(openEvents).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    await Promise.resolve();
    expect(openEvents).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(3_999);
    expect(openEvents).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(1);
    await Promise.resolve();
    expect(openEvents).toHaveBeenCalledTimes(4);
    expect(setConnection).toHaveBeenCalledTimes(3);
    controller.abort();
    await loop;
  });

  it("resets backoff after a stable stream", async () => {
    vi.useFakeTimers();
    const controller = new AbortController();
    let closeStableStream: (() => void) | undefined;
    const openEvents = vi.fn(
      async (
        signal: AbortSignal,
        handlers: { onOpen?: () => void; onEvent: (event: HubStreamEvent) => void },
      ) => {
        handlers.onOpen?.();
        if (openEvents.mock.calls.length === 2) {
          return new Promise<string>((resolve) => {
            closeStableStream = () => resolve("disconnected");
            signal.addEventListener("abort", () => resolve("aborted"), { once: true });
          });
        }
        return "disconnected";
      },
    );
    const client = { openEvents } as unknown as HubClient;
    const loop = runEventLoop({
      client,
      signal: controller.signal,
      isLive: () => !controller.signal.aborted,
      onOpen: vi.fn(),
      onEvent: vi.fn(),
      onUnauthorized: vi.fn(),
      setConnection: vi.fn(),
    });

    await Promise.resolve();
    expect(openEvents).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1_000);
    await Promise.resolve();
    expect(openEvents).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(5_000);
    closeStableStream?.();
    await Promise.resolve();
    await vi.advanceTimersByTimeAsync(1_000);
    await Promise.resolve();
    expect(openEvents).toHaveBeenCalledTimes(3);
    controller.abort();
    await loop;
  });
});
