/**
 * Workspace keyboard ownership: shortcuts belong to the active surface and are
 * released when an overlay or the phone status menu takes the keys.
 */

import "@testing-library/jest-dom/vitest";

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { stubColorScheme } from "../support/appearance";
import {
  appBar,
  boardFloatingBar,
  connectWorkspace,
  installWorkspaceHub,
  openList,
  resetWorkspaceTest,
} from "../support/workspace";

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("Workspace shortcuts", () => {
  it("reserves Shift+F for a selected Board task", async () => {
    await connectWorkspace();
    fireEvent.click(within(boardFloatingBar()).getByRole("button", { name: /inspector/i }));
    expect(fireEvent.keyDown(document, { key: "F", shiftKey: true })).toBe(true);
    /* t4 (Dispatched) is in the default Active perspective; t1 is finished. */
    fireEvent.click(document.querySelector('.atlas-node[data-task-id="t4"]') as HTMLElement);
    expect(fireEvent.keyDown(document, { key: "F", shiftKey: true })).toBe(false);
    await screen.findByText("Work on Publish.");
  });

  it("moves the List selection with the arrow keys and keeps the scope", async () => {
    await connectWorkspace();
    fireEvent.click(screen.getByRole("button", { name: /^all\b/i }));
    openList();
    const rows = await screen.findAllByRole("row");
    // Row 0 is the sticky column header.
    const first = rows[1];
    first.focus();
    fireEvent.keyDown(document, { key: "ArrowDown" });
    await waitFor(() => {
      expect(document.querySelector('.list-row[aria-selected="true"]')).not.toBeNull();
    });
    const selectedOnce = document
      .querySelector('.list-row[aria-selected="true"]')
      ?.getAttribute("data-task-id");
    fireEvent.keyDown(document, { key: "ArrowDown" });
    await waitFor(() => {
      const next = document
        .querySelector('.list-row[aria-selected="true"]')
        ?.getAttribute("data-task-id");
      expect(next).not.toBe(selectedOnce);
    });
    // Keyboard movement opens the Inspector and never changes the workspace.
    expect(document.querySelector(".detail-pane")).not.toBeNull();
  });

  it("advances and retreats the List selection from a focused row, Inspector following", async () => {
    await connectWorkspace();
    fireEvent.click(screen.getByRole("button", { name: /^all\b/i }));
    openList();

    const taskRows = () =>
      Array.from(document.querySelectorAll<HTMLElement>(".list-row[role='row']"));
    await waitFor(() => {
      expect(taskRows().length).toBeGreaterThan(1);
    });
    const [firstRow, secondRow] = taskRows();
    const firstId = firstRow.getAttribute("data-task-id");

    // Establish a selection on the first row, then focus it: the event target
    // is a row, not an input, so the window listener must own the arrows.
    fireEvent.click(firstRow);
    await waitFor(() => {
      expect(firstRow).toHaveAttribute("aria-selected", "true");
    });
    firstRow.focus();
    expect(document.activeElement).toBe(firstRow);

    fireEvent.keyDown(firstRow, { key: "ArrowDown" });
    await waitFor(() => {
      expect(secondRow).toHaveAttribute("aria-selected", "true");
    });
    expect(firstRow).toHaveAttribute("aria-selected", "false");
    // The Inspector follows the keyboard selection.
    expect(document.querySelector(".detail-pane")).not.toBeNull();

    fireEvent.keyDown(secondRow, { key: "ArrowUp" });
    await waitFor(() => {
      expect(firstRow).toHaveAttribute("aria-selected", "true");
    });
    expect(secondRow).toHaveAttribute("aria-selected", "false");
    expect(document.querySelector(".detail-pane")).not.toBeNull();
    expect(
      document.querySelector('.list-row[aria-selected="true"]')?.getAttribute("data-task-id"),
    ).toBe(firstId);
  });

  it("only resets Board zoom when the workspace owns the shortcut", async () => {
    await connectWorkspace();
    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }));
    const zoom = screen.getByRole("button", { name: /reset zoom to 100%/i });
    const previous = zoom.textContent;
    expect(previous).not.toBe("100%");
    fireEvent.click(within(appBar()).getByRole("button", { name: /workers/i }));
    fireEvent.keyDown(screen.getByRole("button", { name: /close workers drawer/i }), { key: "0" });
    expect(zoom.textContent).toBe(previous);
    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.keyDown(document, { key: "0" });
    expect(zoom.textContent).toBe("100%");
  });

  it("keeps the global shortcuts working once a narrow viewport widens", async () => {
    const media = stubColorScheme(false, true);
    await connectWorkspace();
    /* The unified filter bar serves both widths, so the status narrowing is
       always the same control; widening the viewport must not swallow `i`. */
    fireEvent.click(await screen.findByRole("button", { name: /^status$/i }));
    expect(screen.getByRole("menu", { name: /filter by status/i })).toBeInTheDocument();
    fireEvent.keyDown(document, { key: "Escape" });
    act(() => media.setNarrow(false));
    fireEvent.keyDown(document, { key: "i" });
    expect(document.querySelector(".inspector-slot")).toBeInTheDocument();
  });
});
