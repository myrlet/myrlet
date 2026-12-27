// @vitest-environment node

import { afterEach, describe, expect, it, vi } from "vitest";
import { HubClient } from "./client";
import { makeSnapshot } from "../test/fixtures";

const client = new HubClient({ baseUrl: "https://hub.test" });
const json = (value: unknown) => new Response(JSON.stringify(value), { status: 200 });
const first = { tasks: [makeSnapshot("first")], totalTasks: 2, truncated: true, nextCursor: "a:b" };
const last = { tasks: [makeSnapshot("last")], totalTasks: 2, truncated: false, nextCursor: null };

afterEach(() => vi.unstubAllGlobals());

describe("bounded Task reads", () => {
  it("pages a truncated Snapshot by opaque cursor and keeps its Worker observations", async () => {
    const fetch = vi.fn()
      .mockResolvedValueOnce(json({ tasksTruncated: true, tasks: [makeSnapshot("old")], workers: [{ online: true }] }))
      .mockResolvedValueOnce(json(first))
      .mockResolvedValueOnce(json(last));
    vi.stubGlobal("fetch", fetch);
    const snapshot = await client.getSnapshot();
    expect(snapshot.tasks.map((task) => task.id)).toEqual(["first", "last"]);
    expect(snapshot.tasksTruncated).toBe(false);
    expect(snapshot.workers).toEqual([{ online: true }]);
    expect(fetch.mock.calls[2][0]).toBe("https://hub.test/v1/tasks?cursor=a%3Ab&limit=1999");
  });

  it("keeps the parent filter and abort signal on every short page", async () => {
    const fetch = vi.fn().mockResolvedValueOnce(json(first)).mockResolvedValueOnce(json(last));
    vi.stubGlobal("fetch", fetch);
    const { signal } = new AbortController();
    const result = await client.readTaskSummaries("parent", signal);
    expect(result.tasks).toHaveLength(2);
    for (const [url, init] of fetch.mock.calls) {
      expect(new URL(url).searchParams.get("parentTaskId")).toBe("parent");
      expect(init.signal).toBe(signal);
    }
  });

  it("rejects a repeated continuation instead of spinning", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(first)));
    await expect(client.readTaskSummaries()).rejects.toThrow("did not advance");
  });
});

describe("Round reads", () => {
  it("pages the Round history with after and a default limit", async () => {
    const fetch = vi.fn().mockResolvedValue(json({ rounds: [], nextAfter: 5 }));
    vi.stubGlobal("fetch", fetch);
    await client.getTaskRounds("t1", 2);
    const url = new URL(fetch.mock.calls[0][0]);
    expect(url.pathname).toBe("/v1/tasks/t1/rounds");
    expect(url.searchParams.get("after")).toBe("2");
    expect(url.searchParams.get("limit")).toBe("20");
  });

  it("reads one Round by number", async () => {
    const fetch = vi.fn().mockResolvedValue(json({}));
    vi.stubGlobal("fetch", fetch);
    await client.getTaskRound("t1", 3);
    expect(fetch.mock.calls[0][0]).toBe("https://hub.test/v1/tasks/t1/rounds/3");
  });

  it("reads Activity without a Round filter", async () => {
    const fetch = vi.fn().mockResolvedValue(json({ taskId: "t1", items: [], nextSeq: null, truncated: false }));
    vi.stubGlobal("fetch", fetch);
    await client.getTaskActivity("t1", null, 100);
    const url = new URL(fetch.mock.calls[0][0]);
    expect(url.pathname).toBe("/v1/tasks/t1/activity");
    expect(url.searchParams.get("round")).toBeNull();
  });
});
