import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { ToastStack } from "./ToastStack";

afterEach(cleanup);

it("renders an accessible action for a notification Toast and dismisses after acting", () => {
  const onAction = vi.fn();
  const onDismiss = vi.fn();
  render(
    <ToastStack
      toasts={[{
        id: "toast-1",
        message: "Task finished · ABCDEFGHJKMN",
        action: { label: "Open Task", onAction },
      }]}
      onDismiss={onDismiss}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Open Task" }));
  expect(onAction).toHaveBeenCalledTimes(1);
  expect(onDismiss).toHaveBeenCalledWith("toast-1");
});
