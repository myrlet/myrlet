import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { InboxMessage, InboxPage } from "../api/types";
import { useInbox } from "./useInbox";

afterEach(cleanup);

function message(id: string): InboxMessage {
  return { id, taskId: "task-id", senderWorkerId: "w", markdown: id, createdAtMs: 1, readAtMs: null };
}
function page(ids: string, nextCursor: string | null = null): InboxPage {
  return { messages: ids.split("").map(message), nextCursor };
}
function mount(client: HubClient) {
  const fail = vi.fn();
  return { fail, ...renderHook(({ session, revision }) => useInbox(session, revision, true, fail),
    { initialProps: { session: client as HubClient | null, revision: 0 } }) };
}

it("keeps the last visible message across live insertions and short pages", async () => {
  const client = new HubClient({ baseUrl: "" });
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("ab", "c1"))
    .mockResolvedValueOnce(page("c", "c2")).mockResolvedValueOnce(page("xa", "new"))
    .mockResolvedValueOnce(page("bc", "old")).mockResolvedValueOnce(page("d"));
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(2));
  await act(() => result.current.load(true));
  rerender({ session: client, revision: 1 });
  await waitFor(() => expect(result.current.messages.map(m => m.id).join("")).toBe("xabc"));
  expect(read).toHaveBeenLastCalledWith("new", expect.anything(), 2);
  await act(() => result.current.load(true));
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "c1", null, "new", "old"]);
  expect(result.current.hasMore).toBe(false);
});

it("drops late reads after losing Admin access and fences the next session", async () => {
  const client = new HubClient({ baseUrl: "" });
  let finish!: (page: InboxPage) => void;
  const read = vi.spyOn(client, "listInbox").mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  const { result, rerender } = mount(client);
  rerender({ session: null, revision: 1 });
  expect(read.mock.calls[0][1]?.aborted).toBe(true);
  await act(async () => finish(page("a")));
  expect(result.current.messages).toHaveLength(0);
  expect(read).toHaveBeenCalledTimes(1);
});

it("reuses the write key on retry and reads the authoritative result of a concurrent marker change", async () => {
  const client = new HubClient({ baseUrl: "" });
  const m = message("a");
  vi.spyOn(client, "listInbox").mockResolvedValue(page("a"));
  const write = vi.spyOn(client, "setInboxRead").mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce({ ...m, readAtMs: 2 });
  const { result } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  expect(write).not.toHaveBeenCalled();
  await act(() => result.current.toggleRead(m));
  expect(result.current.marker?.error).toBeTruthy();
  await act(() => result.current.toggleRead(m));
  expect(write.mock.calls[0][2]).toBeTruthy();
  expect(write.mock.calls[1][2]).toBe(write.mock.calls[0][2]);
  expect(result.current.messages[0].readAtMs).toBeNull();
});

it("clears forbidden content and reports an expired session", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a"))
    .mockRejectedValueOnce(new HubApiError(403, "Forbidden", "Denied"))
    .mockRejectedValueOnce(new HubApiError(401, "Unauthorized", "Expired"));
  const { result, fail } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.load());
  expect(result.current.messages).toHaveLength(0);
  await act(() => result.current.load());
  expect(fail).toHaveBeenCalledWith(client);
});

it("finishes an in-flight continuation before applying a burst of live updates", async () => {
  const client = new HubClient({ baseUrl: "" });
  let finish!: (p: InboxPage) => void;
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("ab", "cursor"))
    .mockReturnValueOnce(new Promise(resolve => { finish = resolve; }))
    .mockResolvedValueOnce(page("xyzab", "after-b")).mockResolvedValueOnce(page("cd", "after-d"));
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(2));
  act(() => { void result.current.load(true); });
  rerender({ session: client, revision: 1 });
  rerender({ session: client, revision: 2 });
  expect(read).toHaveBeenCalledTimes(2);
  await act(async () => finish(page("cd", "old")));
  await waitFor(() => expect(result.current.loading).toBe(false));
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "cursor", null, "after-b"]);
  expect(result.current.messages.map(m => m.id).join("")).toEqual("xyzabcd");
});

it("stops once a formerly byte-limited page includes the old tail before its last row", async () => {
  const client = new HubClient({ baseUrl: "" });
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a", "short"))
    .mockResolvedValueOnce(page("bc", "older")).mockResolvedValueOnce(page("abcd", "end"))
    .mockResolvedValueOnce(page("ef"));
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.load(true));
  rerender({ session: client, revision: 1 });
  await waitFor(() => expect(result.current.loading).toBe(false));
  // Keep the complete returned page so its opaque continuation remains valid.
  expect(result.current.messages.map(m => m.id)).toEqual(["a", "b", "c", "d"]);
  expect(read).toHaveBeenCalledTimes(3);
  await act(() => result.current.load(true));
  expect(read.mock.calls[3][0]).toBe("end");
});

it("blocks duplicate writes until the committed marker has been reread", async () => {
  const client = new HubClient({ baseUrl: "" });
  const m = message("a");
  let resolve!: (p: InboxPage) => void;
  vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a"))
    .mockReturnValueOnce(new Promise(done => { resolve = done; }));
  const write = vi.spyOn(client, "setInboxRead").mockResolvedValue({ ...m, readAtMs: 2 });
  const { result } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.toggleRead(m));
  expect(result.current.loading).toBe(true);
  await act(() => result.current.toggleRead(m));
  expect(write).toHaveBeenCalledTimes(1);
  await act(async () => resolve({ messages: [{ ...m, readAtMs: 2 }], nextCursor: null }));
  expect(result.current.messages[0].readAtMs).toBe(2);
});

it("retires a failed marker attempt after another operator changes it", async () => {
  const client = new HubClient({ baseUrl: "" });
  const m = message("a");
  const read = vi.spyOn(client, "listInbox").mockResolvedValue(page("a"));
  const write = vi.spyOn(client, "setInboxRead").mockRejectedValue(new Error("lost receipt"));
  const { result } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.toggleRead(m));
  expect(result.current.marker?.error).toBeTruthy();
  read.mockResolvedValueOnce({ messages: [{ ...m, readAtMs: 2 }], nextCursor: null });
  await act(() => result.current.load());
  await act(() => result.current.load());
  expect(result.current.marker).toBeNull();
  await act(() => result.current.toggleRead(m));
  expect(write.mock.calls[0][2]).not.toBe(write.mock.calls[1][2]);
});

it("discards a stale list response after the read-marker request is forbidden", async () => {
  const client = new HubClient({ baseUrl: "" });
  let finish!: (p: InboxPage) => void;
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a"))
    .mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  vi.spyOn(client, "setInboxRead").mockRejectedValueOnce(new HubApiError(403, "Forbidden", "Denied"));
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  rerender({ session: client, revision: 1 });
  await act(() => result.current.toggleRead(message("a")));
  expect(result.current.messages).toHaveLength(0);
  await act(async () => finish(page("a")));
  expect(result.current.messages).toHaveLength(0);
  expect(read.mock.calls[1][1]?.aborted).toBe(true);
  expect(result.current.loading).toBe(false);
  expect(result.current.marker).toBeNull();
});

it("checks beyond the loaded page for unread mail and stops at the first match", async () => {
  const client = new HubClient({ baseUrl: "" });
  const first = { messages: [{ ...message("a"), readAtMs: 4 }], nextCursor: "later" };
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(first)
    .mockResolvedValueOnce(page("b", "tail")).mockResolvedValueOnce(first)
    .mockResolvedValueOnce({ messages: [{ ...message("b"), readAtMs: 5 }], nextCursor: null });
  const fail = vi.fn();
  const { result, rerender } = renderHook((revision: number) => useInbox(client, revision, false, fail), { initialProps: 0 });
  await waitFor(() => expect(result.current.hasUnread).toBe(true));
  expect(result.current.messages).toEqual(first.messages);
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "later"]);
  rerender(1);
  await waitFor(() => expect(result.current.hasUnread).toBe(false));
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "later", null, "later"]);
});

it("keeps an older unread marker through a closed refresh and cancels probes on access loss", async () => {
  const client = new HubClient({ baseUrl: "" });
  const first = { messages: [{ ...message("a"), readAtMs: 4 }], nextCursor: "later" };
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(first).mockResolvedValueOnce(page("b"))
    .mockResolvedValueOnce(page("b")).mockResolvedValueOnce(first).mockReturnValueOnce(new Promise(() => {}));
  const fail = vi.fn();
  const { result, rerender } = renderHook(({ session, revision, open }) => useInbox(session, revision, open, fail),
    { initialProps: { session: client as HubClient | null, revision: 0, open: true } });
  await waitFor(() => expect(result.current.hasUnread).toBe(true));
  await act(() => result.current.load(true));
  rerender({ session: client, revision: 1, open: false });
  await waitFor(() => expect(read).toHaveBeenCalledTimes(5));
  expect(result.current.hasUnread).toBe(true);
  rerender({ session: null, revision: 1, open: false });
  expect(read.mock.calls[4][1]?.aborted).toBe(true);
  expect(result.current.hasUnread).toBe(false);
});

it("follows an older unread match without skipping intervening rows or restarting the search", async () => {
  const client = new HubClient({ baseUrl: "" });
  const first = { messages: [{ ...message("a"), readAtMs: 3 }], nextCursor: "b" };
  const middle = { messages: [{ ...message("b"), readAtMs: 2 }], nextCursor: "c" };
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(first)
    .mockResolvedValueOnce(middle).mockResolvedValueOnce(page("c", "d"))
    .mockResolvedValueOnce(middle).mockResolvedValueOnce(page("c", "d"));
  const { result } = mount(client);
  await waitFor(() => expect(result.current.olderMatch).toBe(true));
  await act(() => result.current.load(true, true));
  expect(result.current.messages.map(m => m.id)).toEqual(["a", "b", "c"]);
  expect(result.current.hasMore).toBe(true);
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "b", "c", "b", "c"]);
});
