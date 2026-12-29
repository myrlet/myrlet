/** Capability writes are Admin-only; Owner sessions get a read-only list. */

import "@testing-library/jest-dom/vitest";

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { CapabilitiesState } from "../state/useCapabilities";
import { CapabilitiesPanel } from "./CapabilitiesPanel";

afterEach(cleanup);

function state(): CapabilitiesState {
  return {
    capabilities: [{ name: "xcode", description: "Xcode is installed", createdAtMs: 1 }],
    loading: false,
    error: null,
    reload: vi.fn(async () => undefined),
    create: vi.fn(),
    remove: vi.fn(),
  };
}

describe("CapabilitiesPanel authorization", () => {
  it("offers add and remove when Admin authority is confirmed", () => {
    render(<CapabilitiesPanel open onClose={vi.fn()} capabilities={state()} canManage />);

    expect(screen.getByRole("form", { name: "Add a capability" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Remove capability xcode" })).toBeInTheDocument();
  });

  it("keeps the list readable but withholds writes without Admin authority", () => {
    render(<CapabilitiesPanel open onClose={vi.fn()} capabilities={state()} canManage={false} />);

    const list = screen.getByRole("list", { name: "Listed capabilities" });
    expect(within(list).getByText("xcode")).toBeInTheDocument();
    expect(screen.queryByRole("form", { name: "Add a capability" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Remove capability xcode" })).toBeNull();
    expect(screen.getByRole("status").textContent).toContain("Admin authority");
  });

  it("requires inline confirmation before removing a capability (I7)", async () => {
    const caps = state();
    render(<CapabilitiesPanel open onClose={vi.fn()} capabilities={caps} canManage />);

    fireEvent.click(screen.getByRole("button", { name: "Remove capability xcode" }));
    expect(caps.remove).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Confirm remove capability xcode" }));
    });
    expect(caps.remove).toHaveBeenCalledWith("xcode");
  });

  it("reports a failed removal on its row, not the unrelated add form", async () => {
    const caps = state();
    vi.mocked(caps.remove).mockRejectedValue(new Error("Still required"));
    render(<CapabilitiesPanel open onClose={vi.fn()} capabilities={caps} canManage />);
    await waitFor(() => expect(screen.getByLabelText("Name")).toHaveFocus());
    fireEvent.click(screen.getByRole("button", { name: "Remove capability xcode" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm remove capability xcode" }));
    expect(await within(screen.getByRole("listitem")).findByRole("alert")).toHaveTextContent("Still required");
    expect(screen.getByRole("listitem")).toHaveFocus();
    expect(screen.getByLabelText("Name")).not.toHaveAttribute("aria-invalid");
  });

  it("cancels remove confirmation on Escape and restores focus to the Remove trigger", () => {
    const caps = state();
    render(<CapabilitiesPanel open onClose={vi.fn()} capabilities={caps} canManage />);
    const trigger = screen.getByRole("button", { name: "Remove capability xcode" });
    trigger.focus();
    fireEvent.click(trigger);
    const cancel = screen.getByRole("button", { name: "Cancel" });
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(cancel, { key: "Escape" });
    expect(screen.queryByRole("group", { name: "Confirm remove xcode" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "Capabilities" })).toBeTruthy();
    expect(document.activeElement).toBe(trigger);
    expect(caps.remove).not.toHaveBeenCalled();
  });
});
