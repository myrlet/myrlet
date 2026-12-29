import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WorkspaceNotices } from "./WorkspaceNotices";

const hub = {
  connection: "connected" as const,
  snapshot: { tasks: [], workers: [], tasksTruncated: false, totalTasks: 0, generatedAtMs: 1 },
  spacesError: null, spacesLoading: false, reloadSpaces: vi.fn(),
  logoutError: null, logoutPending: false, logout: vi.fn(), clearLogoutError: vi.fn(),
};

afterEach(cleanup);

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
