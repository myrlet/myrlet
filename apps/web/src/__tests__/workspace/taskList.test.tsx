/**
 * List and status filtering: five honest counters (or one phone menu) narrow
 * the List and Board, the active pill dismisses, and switching views keeps the
 * filter and selection without ever claiming a verdict.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { stubColorScheme } from "../support/appearance";
import { formatRelativeTime } from "../../format";
import {
  connectWorkspace,
  installWorkspaceHub,
  modeSwitch,
  openBoard,
  openList,
  resetWorkspaceTest,
} from "../support/workspace";

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("List and status filtering", () => {
  it("switches List and Board without losing the status filter or selection, and never claims a verdict", async () => {
    await connectWorkspace();
    openList();

    // Filter from the status bar; the List narrows to the finished Task. The
    // `All` perspective admits terminal states, so reach it before filtering.
    const toolbar = document.querySelector(".filter-bar") as HTMLElement;
    fireEvent.click(within(toolbar).getByRole("button", { name: /^all\b/i }));
    const statusBar = document.querySelector(".status-bar") as HTMLElement;
    fireEvent.click(within(statusBar).getByRole("button", { name: /^handling ended\b/i }));

    await waitFor(() => {
      expect(document.querySelector('.list-row[data-task-id="t1"]')).not.toBeNull();
    });
    expect(document.querySelector('.list-row[data-task-id="t2"]')).toBeNull();
    const pill = screen.getByLabelText(/active status filters/i);
    expect(pill).toHaveTextContent("Handling ended");

    fireEvent.click(document.querySelector('.list-row[data-task-id="t1"]') as HTMLElement);
    await waitFor(() => {
      expect(document.querySelector(".detail-pane")).not.toBeNull();
    });

    await openBoard();
    expect(within(modeSwitch()).getByRole("button", { name: /^board$/i })).toHaveAttribute(
      "data-active",
      "true",
    );

    // Selection survives the switch; the Inspector stays open on it.
    expect(document.querySelector(".inspector-slot")).not.toBeNull();
    expect(document.querySelector('.atlas-node[data-selected="true"]')).not.toBeNull();
    expect(document.querySelector('.atlas-node[data-task-id="t1"]')).not.toBeNull();
    /* The Board's default `Dim` mode keeps non-matching cards in place and
       mutes them, so t2 is present but filtered out rather than removed. */
    expect(
      document.querySelector('.atlas-node[data-task-id="t2"][data-filtered="out"]'),
    ).not.toBeNull();

    // The List still offers its dismissible chip after returning.
    fireEvent.click(within(modeSwitch()).getByRole("button", { name: /^list$/i }));
    await waitFor(() => {
      expect(document.querySelector('.view-body[data-view="list"]')).not.toBeNull();
    });
    expect(document.querySelector(".detail-pane")).not.toBeNull();
    const listPill = screen.getByLabelText(/active status filters/i);
    expect(listPill).toHaveTextContent("Handling ended");

    // The token clears the narrowing without leaving the view.
    fireEvent.click(
      within(listPill).getByRole("button", { name: /remove handling ended filter/i }),
    );
    await waitFor(() => {
      expect(screen.queryByLabelText(/active status filters/i)).toBeNull();
    });
    expect(document.querySelector('.list-row[data-task-id="t1"]')).not.toBeNull();

    // The List stays truthful about the state it shows.
    const listPane = document.querySelector(".task-pane") as HTMLElement;
    expect(listPane).toHaveTextContent("Handling ended");
    expect(listPane).not.toHaveTextContent("Completed");
    expect(listPane).not.toHaveTextContent("Succeeded");
  });

  it("filters the List from the status bar counters with a dismissible token", async () => {
    await connectWorkspace();
    openList();

    const statusBar = document.querySelector(".status-bar") as HTMLElement;
    const queued = within(statusBar).getByRole("button", { name: /^queued\b/i });
    fireEvent.click(queued);

    await waitFor(() => {
      expect(queued).toHaveAttribute("aria-pressed", "true");
    });
    const pill = screen.getByLabelText(/active status filters/i);
    expect(pill).toHaveTextContent("Queued");
    expect(document.querySelector('.list-row[data-task-id="t3"]')).not.toBeNull();
    expect(document.querySelector('.list-row[data-task-id="t2"]')).toBeNull();

    fireEvent.click(within(pill).getByRole("button", { name: /remove queued filter/i }));
    await waitFor(() => {
      expect(screen.queryByLabelText(/active status filters/i)).toBeNull();
    });
    expect(queued).toHaveAttribute("aria-pressed", "false");
    expect(document.querySelector('.list-row[data-task-id="t2"]')).not.toBeNull();
  });

  it("applies the status set from the control bar's menu on a phone", async () => {
    stubColorScheme(false, true);
    await connectWorkspace();
    openList();

    /* The unified bar serves both widths: no native select, and the status
       narrowing is always the same multi-select menu. */
    expect(document.querySelectorAll("select")).toHaveLength(0);
    const trigger = within(document.querySelector(".filter-bar") as HTMLElement).getByRole(
      "button",
      { name: /^status$/i },
    );
    expect(trigger).toHaveAttribute("aria-haspopup", "menu");
    expect(trigger).toHaveAttribute("aria-expanded", "false");

    fireEvent.click(trigger);
    const menu = await screen.findByRole("menu", { name: /filter by status/i });
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(within(menu).getByRole("menuitemcheckbox", { name: /queued/i }));
    /* A multi-select menu stays open while more statuses can be added; close it
       with Escape before reading the workspace. */
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: /filter by status/i })).toBeNull();
    });
    // The selected status becomes a removable token in the bar.
    expect(
      within(screen.getByLabelText(/active status filters/i)).getByText("Queued"),
    ).toBeInTheDocument();
    expect(document.querySelector('.list-row[data-task-id="t3"]')).not.toBeNull();
    expect(document.querySelector('.list-row[data-task-id="t2"]')).toBeNull();

    // Escape peels the narrowing off the workspace without touching selection.
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByLabelText(/active status filters/i)).toBeNull();
    });
    expect(document.querySelector('.list-row[data-task-id="t2"]')).not.toBeNull();
  });

  it("syncs the footer total for a pure inline search, and offers one clear control", async () => {
    await connectWorkspace();
    fireEvent.click(screen.getByRole("button", { name: /^all\b/i }));
    openList();

    const search = screen.getByRole("textbox", { name: /search tasks/i });
    expect(search).toHaveAttribute("type", "text");
    fireEvent.change(search, { target: { value: "Run tests" } });

    const statusBar = document.querySelector(".status-bar") as HTMLElement;
    await waitFor(() => {
      expect(statusBar.textContent ?? "").toMatch(/1 \/ \d+ tasks/);
    });
    // Our own single clear control, never a native search cancel button.
    expect(
      within(document.querySelector(".filter-search") as HTMLElement).getAllByRole("button"),
    ).toHaveLength(1);
  });

  it("clears the active status filter before closing an open Inspector", async () => {
    await connectWorkspace();
    openList();

    const statusBar = document.querySelector(".status-bar") as HTMLElement;
    const queued = within(statusBar).getByRole("button", { name: /^queued\b/i });
    fireEvent.click(queued);
    await waitFor(() => {
      expect(queued).toHaveAttribute("aria-pressed", "true");
      expect(screen.getByLabelText(/active status filters/i)).toBeInTheDocument();
    });

    const listPane = document.querySelector(".task-pane") as HTMLElement;
    fireEvent.click(within(listPane).getByRole("button", { name: /inspector/i }));
    await waitFor(() => {
      expect(document.querySelector(".inspector-pane")).not.toBeNull();
    });

    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(document.querySelector(".active-filter-pill")).toBeNull();
      expect(queued).toHaveAttribute("aria-pressed", "false");
    });
    expect(document.querySelector(".inspector-pane")).not.toBeNull();

    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(document.querySelector(".inspector-slot")).toBeNull();
    });
  });

  it("shows each row's last Hub write as a relative age", async () => {
    await connectWorkspace();
    openList();

    // t4 is dispatched, so it is inside the default Active perspective.
    const updated = document.querySelector(
      '.list-row[data-task-id="t4"] .list-cell-updated',
    ) as HTMLElement;
    expect(updated).not.toBeNull();
    // The row states the same relative wording the Inspector uses; the fixture
    // stamp is a fixed epoch.
    expect(updated.textContent).toMatch(/ago$/);
    expect(updated.textContent).toBe(formatRelativeTime(1_700_000_000_000));
  });

  it("sorts from the Status, Progress, and Updated column headers and marks aria-sort", async () => {
    await connectWorkspace();
    openList();

    const header = (label: string): HTMLElement =>
      document.querySelector(`.list-columns .list-col-${label}`) as HTMLElement;

    // Status starts descending-agnostic: clicking sorts and marks ascending.
    const statusHeader = header("status");
    expect(statusHeader).toHaveAttribute("aria-sort", "none");
    fireEvent.click(within(statusHeader).getByRole("button", { name: /status/i }));
    await waitFor(() => {
      expect(header("status")).toHaveAttribute("aria-sort", "ascending");
      // Only the clicked column is sorted; the others stay neutral.
      expect(header("progress")).toHaveAttribute("aria-sort", "none");
      expect(header("updated")).toHaveAttribute("aria-sort", "none");
    });

    // Clicking the same column flips direction.
    fireEvent.click(within(header("status")).getByRole("button", { name: /status/i }));
    await waitFor(() => {
      expect(header("status")).toHaveAttribute("aria-sort", "descending");
    });

    // A new column takes the sort on its own, and the first one clears.
    fireEvent.click(within(header("updated")).getByRole("button", { name: /updated/i }));
    await waitFor(() => {
      expect(header("updated")).toHaveAttribute("aria-sort", "descending");
      expect(header("status")).toHaveAttribute("aria-sort", "none");
    });

    // TASK and WORKER headers are not sortable controls.
    expect(
      within(document.querySelector(".list-columns .list-col-worker") as HTMLElement).queryByRole(
        "button",
      ),
    ).toBeNull();
  });

  it("keeps the executor kind in the Worker cell's title, not its text", async () => {
    await connectWorkspace();
    openList();

    const chip = document.querySelector(
      '.list-row[data-task-id="t4"] .list-worker-chip',
    ) as HTMLElement;
    expect(chip).not.toBeNull();
    // The visible cell is only the dot plus the Worker name.
    expect(chip.textContent ?? "").not.toContain("Claude Code");
    expect(chip.textContent ?? "").toContain("Worker");
    expect(chip.getAttribute("title") ?? "").toContain("Claude Code");
  });
});
