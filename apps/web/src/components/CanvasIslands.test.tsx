import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { FilterPopover } from "./CanvasIslands";

afterEach(cleanup);

it("moves focus to All before clearing either a single token or the whole filter", () => {
  const clearWorker = vi.fn();
  const clearIsolation = vi.fn();
  const clearStatuses = vi.fn();
  const selectPerspective = vi.fn();
  render(<FilterPopover
    perspective="active" activeCount={1} onSelectPerspective={selectPerspective}
    statuses={new Set(["idle"])} onToggleStatus={vi.fn()} onClearStatuses={clearStatuses}
    statusCounts={{ draft: 0, held: 0, queued: 0, starting: 0, running: 0, idle: 1, closing: 0, finished: 0, cancelled: 0, failed: 0 }}
    workerToken="Builder" onClearWorker={clearWorker} isolated onClearIsolation={clearIsolation}
  />);
  const button = (name: string) => screen.getByRole("button", { name });
  fireEvent.click(button("Filter, 4 non-default filters"));
  const all = button("All");
  clearWorker.mockImplementation(() => expect(document.activeElement).toBe(all));
  fireEvent.click(button("Clear Builder"));
  expect(clearWorker).toHaveBeenCalledTimes(1);
  expect(clearIsolation).not.toHaveBeenCalled();
  expect(clearStatuses).not.toHaveBeenCalled();
  button("Clear filters").focus();
  fireEvent.click(button("Clear filters"));
  expect(selectPerspective).toHaveBeenCalledWith("all");
  expect(clearWorker).toHaveBeenCalledTimes(2);
  expect(clearIsolation).toHaveBeenCalledOnce();
  expect(clearStatuses).toHaveBeenCalledOnce();
});
