import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../api/client";
import { deferred } from "../test/fixtures";
import { runEventLoop } from "./eventStream";

afterEach(() => vi.useRealTimers());

function startLoop() {
  vi.useFakeTimers();
  const controller = new AbortController();
  const streams: Array<ReturnType<typeof deferred<"disconnected">>> = [];
  const openEvents = vi.fn<HubClient["openEvents"]>((_, handlers) => {
    const stream = deferred<"disconnected">();
    streams.push(stream);
    handlers.onOpen?.();
    return stream.promise;
  });
  const loop = runEventLoop({
    client: { openEvents } as unknown as HubClient,
    signal: controller.signal,
    isLive: () => !controller.signal.aborted,
    onOpen: vi.fn(), onEvent: vi.fn(), onUnauthorized: vi.fn(), setConnection: vi.fn(),
  });
  async function disconnect(delay: number) {
    const count = streams.length;
    streams.at(-1)!.resolve("disconnected");
    await vi.advanceTimersByTimeAsync(delay - 1);
    expect(streams).toHaveLength(count);
    await vi.advanceTimersByTimeAsync(1);
    expect(streams).toHaveLength(count + 1);
  }
  async function stopDuringBackoff() {
    streams.at(-1)!.resolve("disconnected");
    await vi.advanceTimersByTimeAsync(0);
    controller.abort();
    await loop;
    expect(vi.getTimerCount()).toBe(0);
  }
  return { disconnect, stopDuringBackoff };
}

it("backs off across open-then-close flaps and caps the delay at eight seconds", async () => {
  const { disconnect, stopDuringBackoff } = startLoop();
  for (const delay of [1000, 2000, 4000, 8000, 8000]) await disconnect(delay);
  await stopDuringBackoff();
});

it("resets backoff only after five seconds of uninterrupted open time", async () => {
  const { disconnect, stopDuringBackoff } = startLoop();
  await disconnect(1000);
  await vi.advanceTimersByTimeAsync(4999);
  await disconnect(2000);
  await vi.advanceTimersByTimeAsync(5000);
  await disconnect(1000);
  await stopDuringBackoff();
});
