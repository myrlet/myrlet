import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import { makeSpace } from "../test/fixtures";
import { SpacesPanel } from "./SpacesPanel";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function makeClient() {
  let spaces = [makeSpace("general", "General"), makeSpace("ops", "Ops")];
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listSpaces").mockImplementation(async () => ({ spaces: [...spaces] }));
  vi.spyOn(client, "createSpace").mockImplementation(async ({ id, name }) => {
    const created = makeSpace(id, name);
    spaces = [...spaces, created];
    return created;
  });
  vi.spyOn(client, "updateSpace").mockImplementation(async (id, { name }) => {
    spaces = spaces.map((s) => (s.id === id ? { ...s, name } : s));
    return spaces.find((s) => s.id === id)!;
  });
  vi.spyOn(client, "deleteSpace").mockImplementation(async (id) => {
    spaces = spaces.filter((s) => s.id !== id);
    return { id, removed: true };
  });
  return client;
}

describe("SpacesPanel", () => {
  it("lists Spaces and lets an Admin create, rename, and delete a non-default Space", async () => {
    const client = makeClient();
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
    const confirmation = screen.getByRole("group", { name: "Confirm delete release" });
    expect(confirmation.closest("li")).toBeNull();
    expect(confirmation.textContent).toMatch(/Space Prompt, Worker grants, Board and Memory documents and their revisions, and Space messages/);
    expect(document.activeElement).toBe(within(confirmation).getByRole("button", { name: "Cancel" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm delete" }));

    await waitFor(() => {
      expect(client.deleteSpace).toHaveBeenCalledWith("release");
      expect(screen.queryByText("Release")).toBeNull();
    });
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "Catalog (2)" }));
  });

  it("keeps an unsaved rename through a catalog revision and cancels it without a write", async () => {
    const client = makeClient();
    const panel = (revision: number) => (
      <SpacesPanel open canManage client={client} revision={revision} onClose={vi.fn()}
        taskCountsBySpace={new Map([["ops", 1]])} />
    );
    const view = render(panel(1));
    const row = (await screen.findByText("Ops")).closest("li")!;
    expect(within(row).getByText("1 task")).toBeTruthy();
    expect(screen.getByText("0 tasks")).toBeTruthy();
    fireEvent.click(within(row).getByRole("button", { name: "Rename" }));
    const input = screen.getByLabelText("New name for ops");
    fireEvent.change(input, { target: { value: "Work in progress" } });
    view.rerender(panel(2));
    await waitFor(() => expect(client.listSpaces).toHaveBeenCalledTimes(2));
    expect(screen.getByDisplayValue("Work in progress")).toBe(input);
    const save = screen.getByRole("button", { name: "Save" });
    save.focus();
    fireEvent.keyDown(save, { key: "Escape" });
    expect(screen.getByText("Ops")).toBeTruthy();
    expect(document.activeElement).toBe(within(row).getByRole("button", { name: "Rename" }));
    expect(client.updateSpace).not.toHaveBeenCalled();
  });

  it("explains 409 conflicts when deleting a Space still referenced by Tasks", async () => {
    const client = makeClient();
    vi.mocked(client.deleteSpace).mockRejectedValueOnce(new HubApiError(409, "SpaceInUse", "space in use"));

    render(<SpacesPanel open canManage client={client} onClose={vi.fn()} />);
    await screen.findByText("Ops");

    const opsRow = screen.getByText("Ops").closest("li")!;
    fireEvent.click(within(opsRow).getByRole("button", { name: "Delete" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm delete" }));

    await screen.findByText(/still referenced by Tasks or Schedules.*Role’s default Space/i);
    expect(screen.getByLabelText("Space ID").hasAttribute("aria-invalid")).toBe(false);
  });

  it("keeps the Space catalog read-only when canManage is false", async () => {
    const client = makeClient();

    render(<SpacesPanel open canManage={false} client={client} onClose={vi.fn()} />);
    await screen.findByText("Ops");

    expect(screen.queryByRole("button", { name: "Add space" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Rename" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
  });

  it("guards a Space draft on dismissal and when inspecting Workers", async () => {
    const onClose = vi.fn();
    const inspect = vi.fn();
    render(<SpacesPanel open canManage client={makeClient()} onClose={onClose} onInspectWorkers={inspect} />);
    await screen.findByText("Ops");
    const input = screen.getByLabelText("Space ID") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "draft" } });
    fireEvent.click(screen.getByLabelText("Close Spaces"));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Keep editing"));
    expect(input.value).toBe("draft");
    fireEvent.click(within(screen.getByText("Ops").closest("li")!).getByText("Workers"));
    expect(inspect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Discard"));
    expect(inspect).toHaveBeenCalledWith("ops");
  });

  it("cancels delete confirmation on Escape and restores focus to the Delete trigger", async () => {
    const client = makeClient();
    render(<SpacesPanel open canManage client={client} onClose={vi.fn()} />);
    await screen.findByText("Ops");
    const row = screen.getByText("Ops").closest("li")!;
    const trigger = within(row).getByRole("button", { name: "Delete" });
    trigger.focus();
    fireEvent.click(trigger);
    const cancel = screen.getByRole("button", { name: "Cancel" });
    expect(document.activeElement).toBe(cancel);
    expect(document.getElementById(cancel.getAttribute("aria-describedby")!)?.textContent).toContain("Space messages");
    const confirm = screen.getByRole("button", { name: "Confirm delete" });
    fireEvent.keyDown(cancel, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(confirm);
    fireEvent.keyDown(confirm, { key: "Tab" });
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(cancel, { key: "Escape" });
    expect(screen.queryByRole("group", { name: "Confirm delete ops" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "Spaces" })).toBeTruthy();
    expect(document.activeElement).toBe(trigger);
    expect(client.deleteSpace).not.toHaveBeenCalled();
  });
});
