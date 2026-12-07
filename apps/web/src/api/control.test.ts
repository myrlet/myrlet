/** Live Task control client methods: paths, bodies, cookie auth, and errors. */

import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "./client";
import { HubApiError } from "./http";
import type { TaskControlReply } from "./types";

afterEach(() => vi.unstubAllGlobals());

const REPLY: TaskControlReply = {
  taskId: "task_1",
  requestId: "req_1",
  operation: "append",
  outcome: "accepted",
  delivery: "followUp",
  state: {
    capabilities: { pause: true, resume: true, steer: false, followUp: true, pauseStopsTools: true },
    condition: "running",
    turnActive: true,
    queuedMessages: 0,
    heldMessages: 1,
  },
};

describe("live Task control client", () => {
  it("POSTs the exact control body to the Task's control path", async () => {
    const fetch = vi.fn<typeof globalThis.fetch>().mockResolvedValue(Response.json(REPLY));
    vi.stubGlobal("fetch", fetch);
    const client = new HubClient({ baseUrl: "https://hub.example" });

    await expect(
      client.sendTaskControl("task_1", {
        requestId: "req_1",
        operation: "append",
        message: "Also update the changelog.",
        delivery: "followUp",
      }),
    ).resolves.toEqual(REPLY);

    const [[url, init]] = fetch.mock.calls;
    expect(url).toBe("https://hub.example/v1/tasks/task_1/control");
    expect(init?.method).toBe("POST");
    expect(init?.credentials).toBe("same-origin");
    expect(new Headers(init?.headers).get("Content-Type")).toBe("application/json");
    expect(JSON.parse(String(init?.body))).toEqual({
      requestId: "req_1",
      operation: "append",
      message: "Also update the changelog.",
      delivery: "followUp",
    });
  });

  it("reads live status with GET and no body", async () => {
    const status: TaskControlReply = {
      ...REPLY,
      requestId: "hub_status",
      operation: "status",
      outcome: "unavailable",
      reason: "workerOffline",
      delivery: undefined,
      state: undefined,
    };
    const fetch = vi.fn<typeof globalThis.fetch>().mockResolvedValue(Response.json(status));
    vi.stubGlobal("fetch", fetch);

    await expect(
      new HubClient({ baseUrl: "" }).getTaskControl("task_1"),
    ).resolves.toEqual(status);
    const [[url, init]] = fetch.mock.calls;
    expect(url).toBe("/v1/tasks/task_1/control");
    expect(init?.method).toBe("GET");
    expect(init?.body).toBeUndefined();
  });

  it("keeps the Hub's malformed-input error verbatim", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof globalThis.fetch>().mockResolvedValue(
        Response.json(
          { error: "InvalidInput", message: "message must be nonblank" },
          { status: 400 },
        ),
      ),
    );
    const failure = new HubClient({ baseUrl: "" }).sendTaskControl("task_1", {
      requestId: "req_1",
      operation: "append",
      message: "  ",
    });
    await expect(failure).rejects.toBeInstanceOf(HubApiError);
    await expect(failure).rejects.toMatchObject({
      status: 400,
      code: "InvalidInput",
      message: "message must be nonblank",
    });
  });
});
