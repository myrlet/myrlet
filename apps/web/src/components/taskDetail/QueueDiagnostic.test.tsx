import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../../api/client";
import type { TaskEligibility } from "../../api/types";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { makeTaskRecord } from "../../test/fixtures";
import { QueueDiagnostic } from "./QueueDiagnostic";

afterEach(cleanup);
const task = makeTaskRecord("waiting", { status: "queued", task: { spaceId: "review" } });
const response: TaskEligibility = { taskId: task.id, claimable: true, blockedBy: [], diagnostics: {
  onlineEligibleWorkerCount: 0, missingCapabilities: [], workerWithPreferredExecutorKindOnline: null,
  workerWithPreferredRoleOnline: null, queuedForMs: 12000,
} };

it("refreshes only on relevant changes and never equates configured capacity with free slots", async () => {
  const client = new HubClient({ baseUrl: "" });
  const read = vi.spyOn(client, "getTaskEligibility").mockResolvedValueOnce(response)
    .mockResolvedValueOnce({ ...response, diagnostics: { ...response.diagnostics, onlineEligibleWorkerCount: 2 } });
  const inspect = vi.fn();
  const hub = { clientRef: { current: client }, failSession: vi.fn(), spaceRevision: 0, workerRevision: 0 } as unknown as WorkspaceHub;
  const panel = (workerRevision: number) => <QueueDiagnostic task={task} hub={{ ...hub, workerRevision }} onInspect={inspect} />;
  const view = render(panel(0));
  await screen.findByText("No eligible workers online");
  expect(screen.queryByText(/no grant/i)).toBeNull();
  view.rerender(panel(0));
  expect(read).toHaveBeenCalledTimes(1);
  view.rerender(panel(1));
  await screen.findByText("2 eligible workers online");
  expect(screen.getByText(/may still have all slots occupied/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Inspect workers" }));
  expect(inspect).toHaveBeenCalledOnce();
});

it("keeps failed eligibility reads retryable and shows missing capabilities", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "getTaskEligibility").mockRejectedValueOnce(new Error("lost"))
    .mockResolvedValueOnce({ ...response, diagnostics: { ...response.diagnostics, missingCapabilities: ["video"] } });
  const hub = { clientRef: { current: client }, failSession: vi.fn() } as unknown as WorkspaceHub;
  render(<QueueDiagnostic task={task} hub={hub} onInspect={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
  await waitFor(() => expect(screen.getByText(/Missing capabilities · video/)).toBeTruthy());
});

it("retains the inspection target through a burst and only commits the trailing read", async () => {
  const client = new HubClient({ baseUrl: "" });
  let complete!: (data: TaskEligibility) => void;
  const read = vi.spyOn(client, "getTaskEligibility").mockResolvedValueOnce(response)
    .mockReturnValueOnce(new Promise(resolve => { complete = resolve; }))
    .mockResolvedValueOnce({ ...response, diagnostics: { ...response.diagnostics, onlineEligibleWorkerCount: 1 } });
  const hub = { clientRef: { current: client }, failSession: vi.fn(), spaceRevision: 0 } as unknown as WorkspaceHub;
  const panel = (workerRevision: number) => <QueueDiagnostic hub={{ ...hub, workerRevision }} task={task} onInspect={vi.fn()} />;
  const view = render(panel(0));
  const button = await screen.findByRole("button", { name: "Inspect workers" });
  button.focus();
  view.rerender(panel(1));
  view.rerender(panel(2));
  view.rerender(panel(3));
  expect(read).toHaveBeenCalledTimes(2);
  expect(document.activeElement).toBe(button);
  expect(screen.getByRole("region").getAttribute("aria-busy")).toBe("true");
  complete(response);
  await screen.findByText("1 eligible worker online");
  expect(read).toHaveBeenCalledTimes(3);
  expect(document.activeElement).toBe(button);
});
