/**
 * Workers overlay: opened from the App Bar and from the Command Palette, laid
 * over the still-mounted workspace, with the flat reported inventory in the
 * master–detail layout.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import {
  appBar,
  connectWorkspace,
  installWorkspaceHub,
  openList,
  resetWorkspaceTest,
} from "../support/workspace";

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("Workers drawer", () => {
  it("opens the Workers overlay over the List with the flat reported inventory", async () => {
    await connectWorkspace();
    openList();

    fireEvent.click(
      within(appBar()).getByRole("button", {
        name: /workers/i,
      }),
    );

    const drawer = await screen.findByRole("dialog", { name: /workers and pairing/i });
    expect(drawer).toHaveClass("workers-panel");
    expect(drawer.parentElement).toHaveClass("workers-backdrop");
    // The telemetry header states the fleet facts in one pill.
    expect(within(drawer).getByLabelText("Worker telemetry")).toHaveTextContent(/Online/);

    // The workspace stays mounted underneath: this is an overlay, not a page.
    expect(document.querySelector('.view-body[data-view="list"]')).not.toBeNull();

    const row = drawer.querySelector<HTMLElement>('[data-worker-id="wkr_00000000000a"]');
    expect(row).not.toBeNull();
    // The detail canvas copies the flat inventory from the Snapshot.
    const detail = within(drawer).getByRole("article", { name: /details$/i });
    expect(detail.textContent ?? "").toMatch(/docker/);
    expect(detail.textContent ?? "").toMatch(/Claude Code/);
    // No advisory capacity, configuration revision, or Delivery epoch survives.
    expect(drawer.textContent ?? "").not.toMatch(/advisory/i);
    expect(drawer.textContent ?? "").not.toMatch(/epoch/i);
    expect(drawer.textContent ?? "").not.toMatch(/revision/i);

    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: /workers and pairing/i })).toBeNull();
    });
  });

  it("opens the Workers overlay from the Command Palette action", async () => {
    await connectWorkspace();

    fireEvent.keyDown(document, { key: "k", ctrlKey: true });
    const palette = await screen.findByRole("dialog", { name: /command palette/i });
    fireEvent.click(within(palette).getByRole("option", { name: /^workers & pairing/i }));

    await waitFor(() => {
      expect(screen.getByRole("dialog", { name: /workers and pairing/i })).toBeInTheDocument();
    });
    expect(screen.queryByRole("dialog", { name: /command palette/i })).toBeNull();
  });
});
