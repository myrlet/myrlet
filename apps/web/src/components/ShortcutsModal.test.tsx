/**
 * The Shortcuts sheet uses the shared modal contract: focus enters it, Tab
 * cannot leave it, and Escape closes exactly this layer.
 */

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ShortcutsModal } from "./ShortcutsModal";

afterEach(cleanup);

describe("ShortcutsModal focus containment", () => {
  it("moves focus into the sheet and wraps Tab inside it", async () => {
    render(<ShortcutsModal open onClose={vi.fn()} />);
    const dialog = screen.getByRole("dialog", { name: "Keyboard shortcuts" });
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));

    const focusable = Array.from(
      dialog.querySelectorAll<HTMLElement>("button:not([disabled])"),
    );
    const first = focusable[0];
    const last = focusable[focusable.length - 1];

    last.focus();
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(document.activeElement).toBe(first);

    first.focus();
    fireEvent.keyDown(dialog, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);
  });

  it("closes on the shared Escape layer", () => {
    const onClose = vi.fn();
    render(<ShortcutsModal open onClose={onClose} />);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
