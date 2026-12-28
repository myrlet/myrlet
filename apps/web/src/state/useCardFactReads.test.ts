import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../api/client";
import type { TaskRecord } from "../api/types";
import { makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { useCardFactReads } from "./useCardFactReads";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("bounds cold demand, avoids repeated visibility reads and ignores callbacks after disposal", async () => {
  let deliver!: (node: HTMLElement) => void;
  const disconnect = vi.fn();
  vi.stubGlobal("IntersectionObserver", class {
    constructor(callback: (entries: Pick<IntersectionObserverEntry, "target" | "isIntersecting">[], source: object) => void) {
      deliver = node => callback([{ target: node, isIntersecting: true }], this);
    }
    observe() {}
    unobserve() {}
    disconnect = disconnect;
  });
  const tasks = Array.from({ length: 500 }, (_, i) => makeSnapshot(`t${i}`, {
    status: "finished", updatedAtMs: i, archivedAtMs: i === 499 ? 1000 : null,
  }));
  const client = new HubClient({ baseUrl: "" });
  const getTask = vi.spyOn(client, "getTask").mockImplementation(async id => ({
    task: makeTaskRecord(id, { updatedAtMs: 500 }), related: [], relatedTruncated: false,
  }));
  const tree: TaskRecord[] = [];
  const frame = () => act(async () => { await new Promise(resolve => requestAnimationFrame(resolve)); });
  const view = renderHook(() => useCardFactReads(client, tasks, undefined, null, tree));
  const node = document.createElement("article");
  node.dataset.taskId = "t1";
  await waitFor(() => expect(view.result.current.factsById.size).toBe(12));
  expect(getTask.mock.calls.map(([id]) => id)).toEqual(Array.from({ length: 12 }, (_, i) => `t${498 - i}`));
  view.result.current.observeCard(node);
  deliver(node);
  await waitFor(() => expect(view.result.current.factsById.has("t1")).toBe(true));
  deliver(node);
  await frame();
  expect(getTask).toHaveBeenCalledTimes(13);
  view.unmount();
  expect(disconnect).toHaveBeenCalledOnce();
  const raf = vi.spyOn(window, "requestAnimationFrame");
  deliver(node);
  expect(raf).not.toHaveBeenCalled();
});
