/**
 * Scoped Prompts modal: one row per scope, Markdown preview, create/edit/delete
 * through the mocked Hub client, byte-size limits, and inline error display.
 */

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubApiError } from "../../api/http";
import type { PromptRecord, PromptSummary, WorkerRecord } from "../../api/types";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { PromptsModal } from "./PromptsModal";

afterEach(cleanup);

const SPACES: readonly TaskSpaceSummary[] = [
  { id: "general", name: "General", taskCount: 0 },
  { id: "homelab", name: "Homelab", taskCount: 2 },
];

const WORKERS: readonly WorkerRecord[] = [
  {
    workerId: "wkr_builder01",
    online: true,
    revoked: false,
    approval: "approved",
    permissionTier: "worker",
    activeTasks: 0,
    name: "Builder",
    roles: [],
    inventory: null,
    unknownCapabilities: [],
    lastSeenAtMs: null,
  },
];

function summary(id: string, name: string, textLength: number): PromptSummary {
  return { id, name, byteLength: textLength, createdAtMs: 10, updatedAtMs: 20 };
}

function record(id: string, name: string, text: string): PromptRecord {
  return { id, name, text, createdAtMs: 10, updatedAtMs: 20 };
}

interface MockClient {
  listPrompts: ReturnType<typeof vi.fn>;
  getPrompt: ReturnType<typeof vi.fn>;
  updatePrompt: ReturnType<typeof vi.fn>;
  deletePrompt: ReturnType<typeof vi.fn>;
}

/** Only the Hub Prompt is configured by default; Space/Worker scopes are unset. */
function client(overrides: Partial<MockClient> = {}): MockClient {
  const base: MockClient = {
    listPrompts: vi.fn().mockResolvedValue({
      prompts: [summary("hub", "myrlet", 16)],
    }),
    getPrompt: vi.fn().mockImplementation(async (id: string) => {
      if (id === "hub") return record("hub", "myrlet", "# Hub\n\nBe precise.");
      throw new HubApiError(404, "NotFound", "not configured");
    }),
    updatePrompt: vi.fn().mockImplementation(async (id: string, request: { text: string }) =>
      record(id, id === "hub" ? "myrlet" : id.slice(id.indexOf(":") + 1), request.text),
    ),
    deletePrompt: vi.fn().mockImplementation(async (id: string) => ({ id, removed: true })),
  };
  return { ...base, ...overrides };
}

function renderModal(hub: MockClient, onClose = vi.fn()) {
  render(
    <PromptsModal
      clientRef={{ current: hub as never }}
      spaces={SPACES}
      workers={WORKERS}
      onClose={onClose}
      onCopyText={() => undefined}
    />,
  );
  return { hub, onClose };
}

describe("PromptsModal", () => {
  it("lists one row per scope and previews the Hub Prompt as Markdown", async () => {
    const hub = client();
    renderModal(hub);

    expect(await screen.findByRole("button", { name: /Hub Configured/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /General · general Not set/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Homelab · homelab Not set/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Builder Configured|Builder Not set/ })).toBeTruthy();

    // The Hub Prompt renders through the Markdown reader, not a raw frame.
    expect(await screen.findByRole("heading", { name: "Hub" })).toBeTruthy();
    expect(await screen.findByText("Be precise.")).toBeTruthy();
    expect(hub.getPrompt).toHaveBeenCalledWith("hub", expect.anything());
  });

  it("shows the normal empty state for an unset scope and creates a Prompt", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Homelab · homelab Not set/ }));

    // A 404 detail read is the empty state, not an error.
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
    expect(screen.queryByText(/not configured/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Create Prompt" }));
    const editor = screen.getByRole("textbox", { name: "Markdown" });
    fireEvent.change(editor, { target: { value: "# Homelab" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(hub.updatePrompt).toHaveBeenCalledWith("space:homelab", { text: "# Homelab" }),
    );
    // After the save the scope is configured and its text previews.
    expect(await screen.findByRole("heading", { name: "Homelab" })).toBeTruthy();
  });

  it("edits an existing Prompt and PUTs the new text", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const editor = screen.getByRole("textbox", { name: "Markdown" });
    fireEvent.change(editor, { target: { value: "# Hub\n\nUpdated." } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(hub.updatePrompt).toHaveBeenCalledWith("hub", { text: "# Hub\n\nUpdated." }),
    );
  });

  it("deletes a Prompt after a confirmation", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");

    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Confirm Prompt deletion" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));

    await waitFor(() => expect(hub.deletePrompt).toHaveBeenCalledWith("hub"));
    // The scope returns to its empty state.
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
  });

  it("surfaces a Hub save error inline and keeps the editor open", async () => {
    const hub = client({
      updatePrompt: vi
        .fn()
        .mockRejectedValue(new HubApiError(400, "InvalidInput", "text must not be blank")),
    });
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Broken" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByText(/text must not be blank/)).toBeTruthy();
    // The editor stays open so the operator can fix the text.
    expect(screen.getByRole("textbox", { name: "Markdown" })).toBeTruthy();
  });

  it("blocks a blank Prompt before it reaches the Hub", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "   " },
    });

    expect(screen.getByText("A Prompt cannot be blank.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Save" }).hasAttribute("disabled")).toBe(true);
    expect(hub.updatePrompt).not.toHaveBeenCalled();
  });

  it("shows the UTF-8 byte size and the 64 KiB limit near the editor", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    await screen.findByRole("textbox", { name: "Markdown" });

    // The Hub text "# Hub\n\nBe precise." is 18 UTF-8 bytes; the limit is 64 KiB.
    expect(screen.getByText(/18 B \/ 64\.0 KiB/)).toBeTruthy();
  });

  it("shows the space-changed catalog error without ending the surface", async () => {
    const hub = client({
      listPrompts: vi
        .fn()
        .mockRejectedValue(new HubApiError(503, "ServiceUnavailable", "prompts unavailable")),
    });
    renderModal(hub);

    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByText(/prompts unavailable/)).toBeTruthy();
  });
});
