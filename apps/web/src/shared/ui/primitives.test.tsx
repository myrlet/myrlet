import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Dialog } from "./Dialog";
import { DropdownMenu, MenuItem } from "./DropdownMenu";
import { Popover, PopoverClose } from "./Popover";
import { Tooltip } from "./Tooltip";

afterEach(cleanup);

it("keeps a scrollable dialog open while dismissing a nested popover", async () => {
  const close = vi.fn();
  render(
    <Dialog label="Frame" onClose={close} fullscreen>
      <Popover label="Telemetry" trigger={<button>Details</button>}>
        <PopoverClose>Return</PopoverClose>
      </Popover>
    </Dialog>,
  );
  const frame = screen.getByRole("dialog", { name: "Frame" });
  fireEvent.scroll(frame);
  fireEvent.click(screen.getByText("Details"));
  const popover = await screen.findByRole("dialog", { name: "Telemetry" });
  fireEvent.keyDown(popover, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Telemetry" })).toBeNull());
  expect(close).not.toHaveBeenCalled();
});

it("runs a single menu action and closes its portal", async () => {
  const action = vi.fn();
  render(
    <DropdownMenu label="Actions" trigger={<button>More</button>}>
      <MenuItem onClick={action}>Inspect</MenuItem>
    </DropdownMenu>,
  );
  fireEvent.click(screen.getByText("More"));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Inspect" }));
  expect(action).toHaveBeenCalledOnce();
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
});

it("preserves the native button and its accessible label under a tooltip", () => {
  const action = vi.fn();
  render(
    <Tooltip label="Copy ID">
      <button aria-label="Copy ID" onClick={action} />
    </Tooltip>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Copy ID" }));
  expect(action).toHaveBeenCalledOnce();
});
