import { cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { deferred } from "../../test/fixtures";
import { useWorkspaceNotices } from "./useWorkspaceNotices";
import { WorkspaceNotices } from "./WorkspaceNotices";

const hub = {
  connection: "connected" as const,
  snapshot: { tasks: [], workers: [], tasksTruncated: false, totalTasks: 0, generatedAtMs: 1 },
  spacesError: null, spacesLoading: false, reloadSpaces: vi.fn(),
  logoutError: null, logoutPending: false, logout: vi.fn(), clearLogoutError: vi.fn(),
};

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

it("confirms a clipboard write only after it resolves and reports both kinds of denial once", async () => {
  const write = deferred<void>();
  const writeText = vi.fn().mockReturnValueOnce(write.promise)
    .mockRejectedValueOnce(new Error("Denied")).mockImplementationOnce(() => { throw new Error("Blocked"); });
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  const notify = vi.fn();
  const { result } = renderHook(() => useWorkspaceNotices({
    notificationAlerts: [], notify, inboxEnabled: false, openInbox: vi.fn(), openTask: vi.fn(),
  }));
  const copy = result.current("Enqueue command", "myrlet update task:one --status queued");
  expect(notify).not.toHaveBeenCalled();
  write.resolve();
  await copy;
  await result.current("Task ID", "one");
  await result.current("Worker ID", "two");
  expect(writeText).toHaveBeenCalledTimes(3);
  expect(notify.mock.calls).toEqual([
    ["Copied Enqueue command"], ["Could not copy Task ID", "error"], ["Could not copy Worker ID", "error"],
  ]);
});

it("keeps focus and separates stream recovery from last-known observations", () => {
  const view = render(<WorkspaceNotices hub={hub} />);
  const trigger = document.body.appendChild(document.createElement("button"));
  trigger.focus();
  view.rerender(<WorkspaceNotices hub={{ ...hub, connection: "connecting", snapshot: null }} />);
  expect(screen.getByRole("status").textContent).toBe("Connecting to Hub…");
  for (const connection of ["reconnecting", "disconnected"] as const) {
    view.rerender(<WorkspaceNotices hub={{ ...hub, connection, spacesError: "Timeout" }} />);
    expect(screen.getByText(connection === "reconnecting" ? "Hub reconnecting…" : "Hub disconnected")).toBeTruthy();
    expect(screen.getByText("Stale Worker and Execution data")).toBeTruthy();
    expect(screen.getByText("Space catalog unavailable")).toBeTruthy();
    expect(view.container.querySelector("button")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  }
  view.rerender(<WorkspaceNotices hub={hub} />);
  expect(screen.getByRole("status").textContent).toBe("");
  expect(document.activeElement).toBe(trigger);
  trigger.remove();
});

it("only retries the catalog read and disables repeat requests while pending", () => {
  const failed = { ...hub, spacesError: "Timeout" };
  const view = render(<WorkspaceNotices hub={failed} />);
  fireEvent.click(screen.getByRole("button", { name: "Retry catalog" }));
  view.rerender(<WorkspaceNotices hub={{ ...failed, spacesLoading: true }} />);
  const pending = screen.getByRole("button", { name: "Retrying…" });
  expect(pending.hasAttribute("disabled")).toBe(true);
  fireEvent.click(pending);
  expect(hub.reloadSpaces).toHaveBeenCalledTimes(1);
  expect(hub.logout).not.toHaveBeenCalled();
});
