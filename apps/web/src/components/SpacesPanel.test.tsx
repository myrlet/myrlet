import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { Space } from "../api/types";
import { SpacesPanel } from "./SpacesPanel";

afterEach(cleanup);

function makeSpace(id: string, name: string): Space {
  return { id, name, createdAtMs: 1_700_000_000_000, updatedAtMs: 1_700_000_001_000 };
}

function makeClient(initial: Space[]) {
  let spaces = [...initial];
  const client = {
    listSpaces: vi.fn(async () => ({ spaces: [...spaces] })),
    createSpace: vi.fn(async ({ id, name }: { id: string; name: string }) => {
      const created = makeSpace(id, name);
      spaces = [...spaces, created];
      return created;
    }),
    updateSpace: vi.fn(async (id: string, { name }: { name: string }) => {
      spaces = spaces.map((s) => (s.id === id ? { ...s, name } : s));
      return spaces.find((s) => s.id === id)!;
    }),
    deleteSpace: vi.fn(async (id: string) => {
      spaces = spaces.filter((s) => s.id !== id);
      return { id, removed: true };
    }),
  } as unknown as HubClient;
  return client;
}

describe("SpacesPanel", () => {
  it("lists Spaces and lets an Admin create, rename, and delete a non-default Space", async () => {
    const client = makeClient([makeSpace("general", "General"), makeSpace("ops", "Ops")]);
    const onMutated = vi.fn();

    render(
      <SpacesPanel
        open
        canManage
        client={client}
        onClose={vi.fn()}
        onMutated={onMutated}
      />,
    );

    await screen.findByText("General");
    expect(screen.getByText("Default")).toBeTruthy();

    // General can be renamed, never deleted.
    const rows = screen.getAllByRole("listitem");
    expect(within(rows[0]).queryByRole("button", { name: "Delete" })).toBeNull();
    expect(within(rows[1]).getByRole("button", { name: "Delete" })).toBeTruthy();

    // Create Space
    fireEvent.change(screen.getByLabelText("Space ID"), { target: { value: "release" } });
    fireEvent.change(screen.getByLabelText("Display name"), { target: { value: "Release" } });
    fireEvent.click(screen.getByRole("button", { name: "Add space" }));

    await waitFor(() => {
      expect(client.createSpace).toHaveBeenCalledWith({ id: "release", name: "Release" });
      expect(screen.getByText("Release")).toBeTruthy();
    });
    expect(onMutated).toHaveBeenCalledTimes(1);

    // Rename Space
    const opsRow = screen.getByText("Ops").closest("li")!;
    fireEvent.click(within(opsRow).getByRole("button", { name: "Rename" }));
    fireEvent.change(screen.getByLabelText("New name for ops"), { target: { value: "Operations" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => {
      expect(client.updateSpace).toHaveBeenCalledWith("ops", { name: "Operations" });
      expect(screen.getByText("Operations")).toBeTruthy();
    });

    // Two-step Delete
    const releaseRow = screen.getByText("Release").closest("li")!;
    fireEvent.click(within(releaseRow).getByRole("button", { name: "Delete" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm delete" }));

    await waitFor(() => {
      expect(client.deleteSpace).toHaveBeenCalledWith("release");
      expect(screen.queryByText("Release")).toBeNull();
    });
  });

  it("explains 409 conflicts when deleting a Space still referenced by Tasks", async () => {
    const client = makeClient([makeSpace("general", "General"), makeSpace("ops", "Ops")]);
    vi.mocked(client.deleteSpace).mockRejectedValueOnce(new HubApiError(409, "SpaceInUse", "space in use"));

    render(<SpacesPanel open canManage client={client} onClose={vi.fn()} />);
    await screen.findByText("Ops");

    const opsRow = screen.getByText("Ops").closest("li")!;
    fireEvent.click(within(opsRow).getByRole("button", { name: "Delete" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm delete" }));

    await screen.findByText(/still referenced by Tasks or Schedules/i);
  });

  it("keeps the Space catalog read-only when canManage is false", async () => {
    const client = makeClient([makeSpace("general", "General"), makeSpace("ops", "Ops")]);

    render(<SpacesPanel open canManage={false} client={client} onClose={vi.fn()} />);
    await screen.findByText("Ops");

    expect(screen.queryByRole("button", { name: "Add space" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Rename" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
  });

  it("cancels delete confirmation on Escape and restores focus to the Delete trigger", async () => {
    const client = makeClient([makeSpace("general", "General"), makeSpace("ops", "Ops")]);
    render(<SpacesPanel open canManage client={client} onClose={vi.fn()} />);
    await screen.findByText("Ops");
    const row = screen.getByText("Ops").closest("li")!;
    const trigger = within(row).getByRole("button", { name: "Delete" });
    trigger.focus();
    fireEvent.click(trigger);
    const cancel = screen.getByRole("button", { name: "Cancel" });
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(cancel, { key: "Escape" });
    expect(screen.queryByRole("group", { name: "Confirm delete ops" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "Spaces" })).toBeTruthy();
    expect(document.activeElement).toBe(trigger);
    expect(client.deleteSpace).not.toHaveBeenCalled();
  });
});
