import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { SpaceGrantList } from "../api/types";
import { makeWorker } from "../test/fixtures";
import { spaceAccess } from "../model/spaceAccess";
import { useSpaceGrants } from "./useAccessFacts";

afterEach(cleanup);

const worker = makeWorker("one");
const testing: SpaceGrantList = { spaceId: "testing", grants: [
  { workerId: worker.workerId, spaceId: "testing", level: "collaborate", createdAtMs: 1, updatedAtMs: 1 },
] };

it("keeps implicit access, explicit grants, trust and missing facts distinct", () => {
  expect(spaceAccess(worker, "general")).toBe("Collaborate");
  expect(spaceAccess({ ...worker, approval: "pending" }, "general")).toBe("Pending approval");
  expect(spaceAccess({ ...worker, revoked: true }, "testing", testing)).toBe("Revoked");
  expect(spaceAccess(worker, "testing", testing)).toBe("Collaborate");
  expect(spaceAccess(worker, "elsewhere", testing)).toBeNull();
  expect(spaceAccess(worker, "testing", null)).toBeNull();
  expect(spaceAccess(makeWorker("two"), "testing", testing)).toBe("No grant");
});

it("does not request General or let a late reply replace a different Space", async () => {
  const client = new HubClient({ baseUrl: "" });
  const session = { clientRef: { current: client }, failSession: vi.fn() };
  let complete!: (page: SpaceGrantList) => void;
  const read = vi.spyOn(client, "listSpaceGrants").mockReturnValueOnce(new Promise(resolve => { complete = resolve; }))
    .mockResolvedValueOnce({ spaceId: "other", grants: [] });
  const { result, rerender } = renderHook((id: string) => useSpaceGrants(session, id, 1), { initialProps: "general" });
  expect(read).not.toHaveBeenCalled();
  rerender("testing");
  rerender("other");
  expect(read.mock.calls[0][1]?.aborted).toBe(true);
  await waitFor(() => expect(result.current.value?.spaceId).toBe("other"));
  await act(async () => complete(testing));
  expect(result.current.value?.spaceId).toBe("other");
});

it("drops a revoked grant immediately on invalidation and scopes retry to the current Space", async () => {
  const client = new HubClient({ baseUrl: "" });
  const session = { clientRef: { current: client }, failSession: vi.fn() };
  const read = vi.spyOn(client, "listSpaceGrants").mockResolvedValueOnce(testing)
    .mockRejectedValueOnce(new Error("timeout")).mockResolvedValueOnce({ ...testing, grants: [] })
    .mockRejectedValueOnce(new HubApiError(401, "Unauthorized", "expired"));
  const { result, rerender } = renderHook((revision: number) => useSpaceGrants(session, "testing", revision), { initialProps: 1 });
  await waitFor(() => expect(result.current.value).toBe(testing));
  rerender(2);
  expect(result.current.value).toBeUndefined();
  await waitFor(() => expect(result.current.value).toBeNull());
  act(() => result.current.retry());
  await waitFor(() => expect(result.current.value?.grants).toHaveLength(0));
  rerender(3);
  await waitFor(() => expect(session.failSession).toHaveBeenCalledWith(client));
  expect(read).toHaveBeenCalledTimes(4);
});

it("does not resurrect a superseded grant when returning through implicit General", async () => {
  const client = new HubClient({ baseUrl: "" });
  const session = { clientRef: { current: client }, failSession: vi.fn() };
  let finish!: (page: SpaceGrantList) => void;
  vi.spyOn(client, "listSpaceGrants").mockResolvedValueOnce(testing)
    .mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  const { result, rerender } = renderHook((id: string) => useSpaceGrants(session, id, 1), { initialProps: "testing" });
  await waitFor(() => expect(result.current.value).toBe(testing));
  rerender("general");
  rerender("testing");
  expect(result.current.value).toBeUndefined();
  await act(async () => finish({ ...testing, grants: [] }));
  expect(result.current.value?.grants).toHaveLength(0);
});
