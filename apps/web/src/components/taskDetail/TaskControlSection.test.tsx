/** Live control section: honest state, capability-gated actions, and answers. */

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import type {
  ControlCapabilities,
  ExecutionControlState,
  TaskControlReply,
  TaskRecord,
} from "../../api/types";
import { makeTaskRecord } from "../../test/fixtures";
import { TaskControlSection } from "./TaskControlSection";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const CAPABILITIES: ControlCapabilities = {
  pause: true,
  resume: true,
  steer: true,
  followUp: true,
  pauseStopsTools: true,
};

function state(overrides: Partial<ExecutionControlState> = {}): ExecutionControlState {
  return {
    capabilities: CAPABILITIES,
    condition: "running",
    turnActive: true,
    queuedMessages: 0,
    heldMessages: 0,
    ...overrides,
  };
}

function statusReply(
  live: ExecutionControlState | null,
  overrides: Partial<TaskControlReply> = {},
): TaskControlReply {
  return {
    taskId: "task-live",
    requestId: "hub_status",
    operation: "status",
    outcome: live === null ? "unavailable" : "accepted",
    ...(live === null ? { reason: "workerOffline" } : { state: live }),
    ...overrides,
  };
}

function noCapabilitiesState(): ExecutionControlState {
  return state({
    capabilities: { pause: false, resume: false, steer: false, followUp: false, pauseStopsTools: false },
  });
}

function dispatched(overrides: Partial<TaskRecord> = {}): TaskRecord {
  return makeTaskRecord("task-live", {
    status: "dispatched",
    claimedWorkerId: "worker-a",
    executorKind: "claude",
    run: {
      executorKind: "claude",
      model: null,
      sessionId: null,
      startedAtMs: 1_000,
      endedAtMs: null,
      usage: null,
    },
    ...overrides,
  });
}

interface FakeClient {
  client: HubClient;
  getTaskControl: ReturnType<typeof vi.fn>;
  sendTaskControl: ReturnType<typeof vi.fn>;
}

function fakeClient(): FakeClient {
  const getTaskControl = vi.fn().mockResolvedValue(statusReply(state()));
  const sendTaskControl = vi.fn();
  return {
    client: { getTaskControl, sendTaskControl } as unknown as HubClient,
    getTaskControl,
    sendTaskControl,
  };
}

async function renderSection(
  fake: FakeClient,
  task: TaskRecord = dispatched(),
  active = true,
) {
  const view = render(
    <TaskControlSection task={task} clientRef={{ current: fake.client }} active={active} />,
  );
  await waitFor(() => expect(screen.getByText("Running")).toBeTruthy());
  return view;
}

describe("TaskControlSection", () => {
  it.each([
    ["running", "Running", "Turn active"],
    ["pausing", "Pausing…", "Turn active"],
    ["paused", "Paused", "No active turn"],
    ["closing", "Closing", "No active turn"],
  ] as const)("renders the %s condition truthfully", async (condition, label, turn) => {
    const fake = fakeClient();
    fake.getTaskControl.mockResolvedValue(statusReply(state({ condition, turnActive: turn === "Turn active" })));
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    expect(await screen.findByText(label)).toBeTruthy();
    expect(screen.getByText(turn)).toBeTruthy();
  });

  it("counts down the paused wait and states queued and held messages", async () => {
    const fake = fakeClient();
    fake.getTaskControl.mockResolvedValue(
      statusReply(
        state({
          condition: "paused",
          turnActive: false,
          waitRemainingMs: 125_000,
          queuedMessages: 1,
          heldMessages: 2,
        }),
      ),
    );
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    expect(await screen.findByText("Paused")).toBeTruthy();
    expect(screen.getByText("Resume within 2m 5s")).toBeTruthy();
    expect(screen.getByText("Queued 1")).toBeTruthy();
    expect(screen.getByText("Held 2")).toBeTruthy();
  });

  it("states an unavailable live condition instead of inventing a state", async () => {
    const fake = fakeClient();
    fake.getTaskControl.mockResolvedValue(statusReply(null));
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    expect(await screen.findByText(/Live control unavailable/)).toBeTruthy();
    expect(screen.getByText(/The claiming Worker is offline/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Pause/ })).toBeNull();
  });

  it("gates Pause and Resume on the reported capabilities and condition", async () => {
    const fake = fakeClient();
    await renderSection(fake);
    expect(screen.getByRole("button", { name: "Pause" })).not.toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Resume" })).toHaveProperty("disabled", true);
  });

  it("disables Pause while closing and enables Resume only while paused", async () => {
    const fake = fakeClient();
    fake.getTaskControl.mockResolvedValue(statusReply(state({ condition: "closing", turnActive: false })));
    const closing = render(
      <TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />,
    );
    await screen.findByText("Closing");
    expect(screen.getByRole("button", { name: "Pause" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Resume" })).toHaveProperty("disabled", true);
    closing.unmount();

    fake.getTaskControl.mockResolvedValue(statusReply(state({ condition: "paused", turnActive: false })));
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Paused");
    expect(screen.getByRole("button", { name: "Pause" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Resume" })).toHaveProperty("disabled", false);
  });

  it("offers no action that the Harness does not support", async () => {
    const fake = fakeClient();
    fake.getTaskControl.mockResolvedValue(
      statusReply(noCapabilitiesState()),
    );
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");
    expect(screen.getByRole("button", { name: "Pause" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Resume" })).toHaveProperty("disabled", true);
    expect(screen.getByLabelText("Append message")).toHaveProperty("disabled", true);
  });

  it("disables Steer for Claude, which cannot steer an active turn", async () => {
    const fake = fakeClient();
    fake.getTaskControl.mockResolvedValue(
      statusReply(state({ capabilities: { ...CAPABILITIES, steer: false } })),
    );
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");
    const steer = screen.getByRole("radio", { name: "Steer" }) as HTMLInputElement;
    expect(steer.disabled).toBe(true);
    expect(screen.getByRole("radio", { name: "Follow-up" })).toHaveProperty("checked", true);
  });

  it("sends an append with the chosen delivery and never pre-fills a steer", async () => {
    const fake = fakeClient();
    fake.sendTaskControl.mockResolvedValue({
      taskId: "task-live",
      requestId: "req",
      operation: "append",
      outcome: "accepted",
      delivery: "followUp",
      state: state(),
    } satisfies TaskControlReply);
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");

    fireEvent.change(screen.getByLabelText("Append message"), {
      target: { value: "  Also update the changelog.  " },
    });
    fireEvent.submit(screen.getByRole("button", { name: "Append" }).closest("form")!);

    await waitFor(() => expect(fake.sendTaskControl).toHaveBeenCalledTimes(1));
    const [taskId, request] = fake.sendTaskControl.mock.calls[0];
    expect(taskId).toBe("task-live");
    expect(request).toMatchObject({
      operation: "append",
      message: "Also update the changelog.",
      delivery: "followUp",
    });
    expect(request.requestId).toMatch(/^[A-Za-z0-9_-]{1,64}$/);
    expect(await screen.findByText("Accepted · Append message")).toBeTruthy();
    expect(screen.getByText(/Accepted as a follow-up; it has not been delivered yet\./)).toBeTruthy();
    /* A definitive answer releases the draft. */
    expect((screen.getByLabelText("Append message") as HTMLTextAreaElement).value).toBe("");
  });

  it("clears the draft on a definitive rejected answer", async () => {
    const fake = fakeClient();
    fake.sendTaskControl.mockResolvedValue({
      taskId: "task-live",
      requestId: "req",
      operation: "append",
      outcome: "rejected",
      reason: "closing",
    } satisfies TaskControlReply);
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");

    const draft = screen.getByLabelText("Append message") as HTMLTextAreaElement;
    fireEvent.change(draft, { target: { value: "Too late" } });
    fireEvent.submit(screen.getByRole("button", { name: "Append" }).closest("form")!);

    expect(await screen.findByText("Rejected · Append message")).toBeTruthy();
    /* `rejected` is definitive, so the current form clears the draft. */
    expect(draft.value).toBe("");
  });

  it("keeps the draft on an HTTP 200 uncertain answer and retries the same ID", async () => {
    const fake = fakeClient();
    const uncertain = {
      taskId: "task-live",
      requestId: "req",
      operation: "append",
      outcome: "uncertain",
      reason: "replyTimeout",
    } satisfies TaskControlReply;
    fake.sendTaskControl.mockResolvedValue(uncertain);
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");

    const draft = screen.getByLabelText("Append message") as HTMLTextAreaElement;
    fireEvent.change(draft, { target: { value: "Keep this on uncertainty" } });
    fireEvent.submit(screen.getByRole("button", { name: "Append" }).closest("form")!);

    const retry = await screen.findByRole("button", { name: "Retry same request" });
    expect(screen.getByText("Uncertain · Append message")).toBeTruthy();
    expect(draft.value).toBe("Keep this on uncertainty");
    const firstId = fake.sendTaskControl.mock.calls[0][1].requestId;

    fireEvent.click(retry);
    await waitFor(() => expect(fake.sendTaskControl).toHaveBeenCalledTimes(2));
    expect(fake.sendTaskControl.mock.calls[1][1]).toEqual(fake.sendTaskControl.mock.calls[0][1]);
    expect(fake.sendTaskControl.mock.calls[1][1].requestId).toBe(firstId);
  });

  it("shows the toolsMayContinue caveat after a Codex pause", async () => {
    const fake = fakeClient();
    fake.getTaskControl.mockResolvedValue(
      statusReply(state({ capabilities: { ...CAPABILITIES, pauseStopsTools: false } })),
    );
    fake.sendTaskControl.mockResolvedValue({
      taskId: "task-live",
      requestId: "req",
      operation: "pause",
      outcome: "accepted",
      reason: "toolsMayContinue",
      state: state({ capabilities: { ...CAPABILITIES, pauseStopsTools: false }, condition: "paused" }),
    } satisfies TaskControlReply);
    render(
      <TaskControlSection
        task={dispatched({ executorKind: "codex" })}
        clientRef={{ current: fake.client }}
        active
      />,
    );
    await screen.findByText("Running");
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    expect(await screen.findByText("Accepted · Pause")).toBeTruthy();
    expect(screen.getByText(/Agent turn stopped; tool processes may still be running\./)).toBeTruthy();
  });

  it("keeps the Codex tools-may-continue caveat visible before and while paused", async () => {
    const fake = fakeClient();
    const codex = { ...CAPABILITIES, pauseStopsTools: false };
    fake.getTaskControl.mockResolvedValue(statusReply(state({ capabilities: codex })));
    const view = render(
      <TaskControlSection
        task={dispatched({ executorKind: "codex" })}
        clientRef={{ current: fake.client }}
        active
      />,
    );
    await screen.findByText("Running");
    expect(screen.getByText(/tool processes started by the Harness may keep running/)).toBeTruthy();
    view.unmount();

    fake.getTaskControl.mockResolvedValue(
      statusReply(state({ capabilities: codex, condition: "paused", turnActive: false })),
    );
    render(
      <TaskControlSection
        task={dispatched({ executorKind: "codex" })}
        clientRef={{ current: fake.client }}
        active
      />,
    );
    await screen.findByText("Paused");
    expect(screen.getByText(/tool processes started by the Harness may keep running/)).toBeTruthy();
  });

  it("disables Append while closing and keeps the draft after an ambiguous failure", async () => {
    const fake = fakeClient();
    fake.getTaskControl.mockResolvedValue(
      statusReply(state({ condition: "closing", turnActive: false })),
    );
    const closing = render(
      <TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />,
    );
    await screen.findByText("Closing");
    expect(screen.getByLabelText("Append message")).toHaveProperty("disabled", true);
    closing.unmount();

    fake.getTaskControl.mockResolvedValue(statusReply(state()));
    fake.sendTaskControl.mockRejectedValue(new HubApiError(0, "Network", "failed to fetch"));
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");
    const draft = screen.getByLabelText("Append message");
    fireEvent.change(draft, { target: { value: "Keep this after ambiguity" } });
    fireEvent.submit(screen.getByRole("button", { name: "Append" }).closest("form")!);
    expect(await screen.findByRole("button", { name: "Retry same request" })).toBeTruthy();
    expect((draft as HTMLTextAreaElement).value).toBe("Keep this after ambiguity");
  });

  it("shows heldByWorker as queued, never delivered, and keeps other reasons honest", async () => {
    const fake = fakeClient();
    fake.sendTaskControl.mockResolvedValue({
      taskId: "task-live",
      requestId: "req",
      operation: "append",
      outcome: "accepted",
      delivery: "followUp",
      reason: "heldByWorker",
      state: state({ heldMessages: 1 }),
    } satisfies TaskControlReply);
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");
    fireEvent.change(screen.getByLabelText("Append message"), { target: { value: "next" } });
    fireEvent.submit(screen.getByRole("button", { name: "Append" }).closest("form")!);
    expect(await screen.findByText(/Queued by the Worker; not yet delivered\./)).toBeTruthy();
    expect(screen.queryByText(/has been delivered/)).toBeNull();
  });

  it.each([
    ["rejected", "notPaused", "The execution is not paused."],
    ["unsupported", "notSupported", "The Harness does not offer this operation."],
    ["unavailable", "noLiveExecution", "The Worker holds no live execution for this Task."],
  ] as const)("states a %s outcome with its reason", async (outcome, reason, text) => {
    const fake = fakeClient();
    fake.sendTaskControl.mockResolvedValue({
      taskId: "task-live",
      requestId: "req",
      operation: "pause",
      outcome,
      reason,
    } satisfies TaskControlReply);
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    expect(await screen.findByText(/· Pause$/)).toBeTruthy();
    expect(screen.getByText(text)).toBeTruthy();
  });

  it("offers Retry same request after uncertain and re-sends the same requestId", async () => {
    const fake = fakeClient();
    const uncertain = {
      taskId: "task-live",
      requestId: "req",
      operation: "pause",
      outcome: "uncertain",
      reason: "replyTimeout",
    } satisfies TaskControlReply;
    fake.sendTaskControl.mockResolvedValue(uncertain);
    render(<TaskControlSection task={dispatched()} clientRef={{ current: fake.client }} active />);
    await screen.findByText("Running");

    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    const retry = await screen.findByRole("button", { name: "Retry same request" });
    expect(screen.getByText("Uncertain · Pause")).toBeTruthy();
    expect(screen.getByText("The Worker did not answer in time.")).toBeTruthy();
    const firstId = fake.sendTaskControl.mock.calls[0][1].requestId;

    fireEvent.click(retry);
    await waitFor(() => expect(fake.sendTaskControl).toHaveBeenCalledTimes(2));
    expect(fake.sendTaskControl.mock.calls[1][1]).toEqual(fake.sendTaskControl.mock.calls[0][1]);
    expect(fake.sendTaskControl.mock.calls[1][1].requestId).toBe(firstId);
  });

  it("does not render or poll for terminal or non-interactive Tasks", async () => {
    vi.useFakeTimers();
    const fake = fakeClient();
    const { container } = render(
      <TaskControlSection
        task={dispatched({ status: "finished" })}
        clientRef={{ current: fake.client }}
        active
      />,
    );
    const process = render(
      <TaskControlSection
        task={dispatched({
          executorKind: "process",
          run: { executorKind: "process", model: null, sessionId: null, startedAtMs: 1_000, endedAtMs: null, usage: null },
        })}
        clientRef={{ current: fake.client }}
        active
      />,
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(12_000);
    });
    expect(fake.getTaskControl).not.toHaveBeenCalled();
    expect(container.querySelector(".task-control-section")).toBeNull();
    expect(process.container.querySelector(".task-control-section")).toBeNull();
  });
});
