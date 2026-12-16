import { useState } from "react";
import { Dialog } from "../shared/ui/Dialog";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WorkbenchShell } from "./WorkbenchShell";

afterEach(cleanup);
it("keeps shortcuts local to the workbench and out of editable fields", () => {
  const step = vi.fn();
  const close = vi.fn();
  render(
    <WorkbenchShell
      label="Details"
      header={<span>Tasks</span>}
      onClose={close}
      onStep={step}
      fallbackRef={{ current: null }}
    >
      <input aria-label="Search" />
    </WorkbenchShell>,
  );
  const dialog = screen.getByRole("dialog");
  fireEvent.keyDown(screen.getByRole("textbox"), { key: "j" });
  fireEvent.keyDown(dialog, { key: "k", metaKey: true });
  fireEvent.keyDown(dialog, { key: "ArrowDown", shiftKey: true });
  expect(step).not.toHaveBeenCalled();
  fireEvent.keyDown(dialog, { key: "ArrowDown" });
  expect(step).toHaveBeenCalledWith(1);
  fireEvent.scroll(dialog);
  expect(close).not.toHaveBeenCalled();
  fireEvent.click(screen.getByLabelText("Close workbench"));
  expect(close).toHaveBeenCalledOnce();
});

it("dismisses on backdrop press while Escape closes only the nested dialog", () => {
  const close = vi.fn();
  function Harness() {
    const [nested, setNested] = useState(false);
    return (
      <WorkbenchShell label="Workers" header={null} onClose={close} fallbackRef={{ current: null }}>
        <button onClick={() => setNested(true)}>Edit</button>
        {nested && (
          <Dialog label="Edit worker" onClose={() => setNested(false)}>
            Settings
          </Dialog>
        )}
      </WorkbenchShell>
    );
  }
  render(<Harness />);
  fireEvent.click(screen.getByText("Edit"));
  fireEvent.keyDown(screen.getByRole("dialog", { name: "Edit worker" }), { key: "Escape" });
  expect(screen.queryByText("Settings")).toBeNull();
  expect(close).not.toHaveBeenCalled();
  const backdrop = document.querySelector("[data-dialog-shade]")!;
  fireEvent.pointerDown(backdrop, { button: 0, pointerType: "mouse" });
  fireEvent.mouseDown(backdrop, { button: 0 });
  fireEvent.click(backdrop);
  expect(close).toHaveBeenCalledOnce();
});
