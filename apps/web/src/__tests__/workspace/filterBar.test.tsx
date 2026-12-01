/**
 * Unified filter bar: the perspective switch, the multi-select status menu, the
 * inline query, and the removable status pills. The bar decides which Tasks a
 * view shows; it never claims anything about a Task's outcome.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ComponentProps } from "react";

import type { TaskStatus } from "../../api/types";
import { BoardFilterMode, FilterBar } from "../../components/FilterBar";

const COUNTS: Record<TaskStatus, number> = {
  held: 1,
  queued: 2,
  dispatched: 1,
  finished: 0,
  cancelled: 0,
};

const CATEGORIES = [{ name: "general", taskCount: 4 }] as const;

function mount(overrides: Partial<ComponentProps<typeof FilterBar>> = {}) {
  const handlers = {
    onSelectPerspective: vi.fn(),
    onToggleStatus: vi.fn(),
    onClearStatuses: vi.fn(),
    onChangeQuery: vi.fn(),
    onSelectCategory: vi.fn(),
  };
  render(
    <FilterBar
      perspective="active"
      activeCount={4}
      totalCount={9}
      allTasksCount={27}
      statuses={new Set<TaskStatus>()}
      statusCounts={COUNTS}
      query=""
      categories={CATEGORIES}
      currentCategory="general"
      {...handlers}
      {...overrides}
    />,
  );
  return handlers;
}

afterEach(cleanup);

describe("FilterBar", () => {
  it("switches perspective and always shows both honest counts", () => {
    const handlers = mount();
    const active = screen.getByRole("button", { name: /active/i });
    const all = screen.getByRole("button", { name: /^all/i });
    expect(active).toHaveAttribute("aria-pressed", "true");
    expect(active).toHaveTextContent("4");
    expect(all).toHaveTextContent("9");

    fireEvent.click(all);
    expect(handlers.onSelectPerspective).toHaveBeenCalledWith("all");
  });

  it("opens the status menu, reports counts, and disables an empty state", async () => {
    const handlers = mount();
    fireEvent.click(screen.getByRole("button", { name: /^status/i }));
    const menu = await screen.findByRole("menu", { name: /filter by status/i });

    const dispatched = within(menu).getByRole("menuitemcheckbox", { name: /dispatched/i });
    expect(dispatched).toHaveTextContent("1");
    fireEvent.click(dispatched);
    expect(handlers.onToggleStatus).toHaveBeenCalledWith("dispatched");

    // A status with no Task in the perspective is stated, not selectable.
    const finished = within(menu).getByRole("menuitemcheckbox", { name: /handling ended/i });
    expect(finished).toBeDisabled();
  });

  it("shows selected statuses as removable pills and clears them", () => {
    const handlers = mount({ statuses: new Set<TaskStatus>(["queued", "dispatched"]) });
    const group = screen.getByLabelText(/active status filters/i);
    expect(within(group).getByText("Queued")).toBeInTheDocument();
    expect(within(group).getByText("Dispatched")).toBeInTheDocument();

    fireEvent.click(within(group).getByRole("button", { name: /remove queued filter/i }));
    expect(handlers.onToggleStatus).toHaveBeenCalledWith("queued");
  });

  it("reports inline query edits and Escape clears them", () => {
    const handlers = mount();
    const input = screen.getByRole("searchbox", { name: /search tasks/i });
    fireEvent.change(input, { target: { value: "build" } });
    expect(handlers.onChangeQuery).toHaveBeenCalledWith("build");

    const withQuery = mount({ query: "build" });
    expect(withQuery.onChangeQuery).not.toHaveBeenCalled();
    const activeInput = screen.getAllByRole("searchbox", { name: /search tasks/i })[1];
    fireEvent.keyDown(activeInput, { key: "Escape" });
    expect(withQuery.onChangeQuery).toHaveBeenCalledWith("");
  });

  it("offers the Board Dim | Hide switch only where it is passed", () => {
    const onChange = vi.fn();
    render(<BoardFilterMode mode="dim" onChange={onChange} disabled={false} />);
    expect(screen.getByRole("button", { name: "Dim" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "Hide" }));
    expect(onChange).toHaveBeenCalledWith("hide");
  });
});

describe("FilterBar sort control", () => {
  it("reports the chosen sort key", async () => {
    const onSort = vi.fn();
    mount({ onSort });
    fireEvent.click(screen.getByRole("button", { name: /^sort/i }));
    const menu = await screen.findByRole("menu", { name: /sort tasks/i });
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: /updated/i }));
    expect(onSort).toHaveBeenCalledWith("updated");
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: /sort tasks/i })).toBeNull();
    });
  });
});
