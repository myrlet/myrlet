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
  expect(step).not.toHaveBeenCalled();
  fireEvent.keyDown(dialog, { key: "ArrowDown" });
  expect(step).toHaveBeenCalledWith(1);
  fireEvent.scroll(dialog);
  expect(close).not.toHaveBeenCalled();
  fireEvent.click(screen.getByLabelText("Close workbench"));
  expect(close).toHaveBeenCalledOnce();
});
