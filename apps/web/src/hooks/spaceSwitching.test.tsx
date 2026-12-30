import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { GlobalSnapshot, TaskListResponse, TaskReadResponse } from "../api/types";
import { useHub } from "../state/useHub";
import { useWorkspaceModel } from "../state/useWorkspaceModel";
import { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { canvasSelection, useWorkspaceStore } from "../state/useWorkspaceStore";
import { deferred, makeSnapshot, makeSpace, makeTaskRecord, makeTree } from "../test/fixtures";

const client = HubClient.prototype;
const store = useWorkspaceStore.getState;
const tasks = [makeSnapshot("a", { spaceId: "alpha" }), makeSnapshot("b", { spaceId: "beta" })];

afterEach(() => {
  cleanup();
  store().resetWorkspaceUi();
  vi.restoreAllMocks();
});

async function renderWorkspace() {
  vi.spyOn(client, "openEvents").mockImplementation((signal, handlers) => new Promise(resolve => {
    handlers.onOpen?.();
    signal.addEventListener("abort", () => resolve("aborted"), { once: true });
  }));
  vi.spyOn(client, "getSecurityTrust").mockResolvedValue({ requireWorkerApproval: true });
  vi.spyOn(client, "listCapabilities").mockResolvedValue({ capabilities: [] });
  vi.spyOn(client, "listSpaces").mockResolvedValue({ spaces: [makeSpace("alpha"), makeSpace("beta")] });
  const snapshot = vi.spyOn(client, "getSnapshot").mockResolvedValue({
    generatedAtMs: 2, tasksTruncated: false, totalTasks: tasks.length, workers: [], tasks,
  });
  const { result } = renderHook(() => {
    const hub = useHub();
    const model = useWorkspaceModel({ tasks: hub.tasks, workers: hub.workers, catalog: hub.spaces });
    return { hub, model, navigation: useWorkspaceNavigation(hub.selectTask) };
  });
  await waitFor(() => expect(result.current.hub.connection).toBe("connected"));
  return { result, snapshot };
}

it("fences a late child page and a 401 across alpha → beta → alpha, even for the same Task ID", async () => {
  const { result } = await renderWorkspace();
  const a = makeTaskRecord("a", { task: { spaceId: "alpha" } });
  const latest = { ...a, updatedAtMs: 3 };
  const children = deferred<TaskListResponse>();
  const beta = deferred<TaskReadResponse>();
  const read = vi.spyOn(client, "getTask")
    .mockResolvedValueOnce({ task: a, related: [], relatedTruncated: false })
    .mockReturnValueOnce(beta.promise)
    .mockResolvedValueOnce({ task: latest, related: [], relatedTruncated: false });
  vi.spyOn(client, "getTaskTree")
    .mockResolvedValueOnce(makeTree("a", [a], { truncated: true }))
    .mockResolvedValueOnce(makeTree("a", [latest]));
  const page = vi.spyOn(client, "readTaskSummaries").mockReturnValue(children.promise);
  const open = (space: string, id: string) => act(async () => {
    result.current.model.changeSpace(space);
    result.current.navigation.open(id, "Topology");
  });

  await open("alpha", "a");
  expect(result.current.hub.detailLoading).toBe(true);
  await open("beta", "b");
  expect(page.mock.calls[0][1]?.aborted).toBe(true);
  expect(result.current.hub.selectedTask).toBeNull();
  expect(result.current.model.scopedTasks).toEqual([tasks[1]]);
  await open("alpha", "a");
  expect(read.mock.calls.map(([id]) => id)).toEqual(["a", "b", "a"]);
  expect(read.mock.calls[1][1]?.aborted).toBe(true);
  await act(async () => {
    beta.reject(new HubApiError(401, "Unauthorized", "old selection"));
    children.resolve({ tasks: [makeSnapshot("old")], totalTasks: 1, truncated: false, nextCursor: null });
  });
  expect(result.current.hub).toMatchObject({
    connection: "connected", selectedTask: { id: "a", updatedAtMs: 3 },
    selectedTree: { rootTaskId: "a", truncated: false }, detailLoading: false, detailError: null,
  });
  expect(canvasSelection(store())).toBe("a");
  expect(result.current.model.scopedTasks).toEqual([tasks[0]]);
});

it("drops the previous session's successful Snapshot without restoring an old Space highlight or filter", async () => {
  const { result, snapshot } = await renderWorkspace();
  const late = deferred<GlobalSnapshot>();
  snapshot.mockReturnValueOnce(late.promise);
  const pending = result.current.hub.refreshSnapshot();
  act(() => result.current.hub.disconnect());
  await act(async () => { await result.current.hub.restore(); });
  act(() => result.current.model.changeSpace("alpha"));
  act(() => {
    store().locateTask("a");
    store().setIsolated(true);
    result.current.model.toggleStatus("running");
    result.current.model.setFocusWorkerId("w");
  });
  act(() => result.current.model.changeSpace("beta"));
  await act(async () => {
    late.resolve({ generatedAtMs: 1, tasksTruncated: false, totalTasks: 1, workers: [], tasks: [tasks[0]] });
    await pending;
  });
  expect(result.current.model).toMatchObject({ currentSpace: "beta", visibleTasks: [tasks[1]], focusWorkerId: null });
  expect(store()).toMatchObject({ isolated: false, locatedTaskId: null });
});
