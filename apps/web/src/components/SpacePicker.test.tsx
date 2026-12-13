import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ALL_TASKS } from "../model/taskSpaces";
import { SpacePicker } from "./SpacePicker";

afterEach(cleanup);

it("closes the Space menu immediately on selection, including the current space", () => {
  const select = vi.fn();
  render(
    <SpacePicker
      spaces={[{ id: "docs", name: "Docs", taskCount: 2 }]}
      currentSpace={ALL_TASKS}
      totalTaskCount={2}
      onSelectSpace={select}
    />,
  );
  for (const name of [/All Tasks/, /Docs/]) {
    fireEvent.click(screen.getByRole("button", { name: /Choose Space/ }));
    fireEvent.click(screen.getByRole("menuitemradio", { name }));
    expect(screen.queryByRole("menu")).toBeNull();
  }
  expect(select).toHaveBeenCalledWith("docs", expect.anything());
});
