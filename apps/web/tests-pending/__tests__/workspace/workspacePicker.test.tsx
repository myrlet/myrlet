import "@testing-library/jest-dom/vitest";

import { readFileSync } from "node:fs";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { WorkspacePicker } from "../../components/WorkspacePicker";

const WORKSPACES = [
  { id: "general", name: "General", taskCount: 4 },
  { id: "release", name: "Release", taskCount: 2 },
] as const;

const pickerCss = readFileSync("src/styles/workspace-picker.css", "utf8");

/** The declarations of the rule whose selector starts with `selector`. */
function ruleBody(selector: string): string {
  const start = pickerCss.indexOf(`${selector} {`);
  expect(start).toBeGreaterThanOrEqual(0);
  const open = pickerCss.indexOf("{", start);
  const close = pickerCss.indexOf("}", open);
  expect(open).toBeGreaterThan(start);
  expect(close).toBeGreaterThan(open);
  return pickerCss.slice(open, close);
}

afterEach(cleanup);

describe("WorkspacePicker", () => {
  it("uses an accessible custom menu with keyboard navigation, Escape, and focus return", async () => {
    render(
      <WorkspacePicker
        workspaces={WORKSPACES}
        currentWorkspace="general"
        totalTaskCount={6}
        onSelectWorkspace={() => undefined}
      />,
    );

    const trigger = screen.getByRole("button", { name: /workspace: General, 4 tasks/i });
    expect(trigger).toHaveTextContent("工作区");
    expect(trigger).toHaveTextContent("4");
    expect(trigger).toHaveAttribute("aria-haspopup", "menu");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    expect(document.querySelectorAll("select")).toHaveLength(0);

    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    const menu = await screen.findByRole("menu", { name: "Workspace" });
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    const allTasks = within(menu).getByRole("menuitemradio", { name: /all tasks, 6 tasks/i });
    const general = within(menu).getByRole("menuitemradio", { name: /General, 4 tasks/i });
    const release = within(menu).getByRole("menuitemradio", { name: /Release, 2 tasks/i });
    expect(general).toHaveAttribute("aria-checked", "true");
    expect(document.activeElement).toBe(general);

    fireEvent.keyDown(general, { key: "ArrowDown" });
    expect(document.activeElement).toBe(release);
    fireEvent.keyDown(release, { key: "Home" });
    expect(document.activeElement).toBe(allTasks);
    fireEvent.keyDown(general, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "Workspace" })).toBeNull();
    });
    expect(document.activeElement).toBe(trigger);
  });

  it("selects with the pointer, returns focus, and dismisses on an outside press", async () => {
    const selected = vi.fn();
    render(
      <WorkspacePicker
        workspaces={WORKSPACES}
        currentWorkspace="general"
        totalTaskCount={6}
        onSelectWorkspace={selected}
      />,
    );
    const trigger = screen.getByRole("button", { name: /workspace: General/i });

    fireEvent.click(trigger);
    let menu = await screen.findByRole("menu", { name: "Workspace" });
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: /Release, 2 tasks/i }));
    expect(selected).toHaveBeenCalledWith("release");
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "Workspace" })).toBeNull();
    });
    expect(document.activeElement).toBe(trigger);

    fireEvent.click(trigger);
    menu = await screen.findByRole("menu", { name: "Workspace" });
    expect(menu).toBeInTheDocument();
    fireEvent.mouseDown(document.body);
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "Workspace" })).toBeNull();
    });
  });

  it("matches the menu to the trigger's width instead of widening it", async () => {
    render(
      <WorkspacePicker
        workspaces={WORKSPACES}
        currentWorkspace="general"
        totalTaskCount={6}
        onSelectWorkspace={() => undefined}
      />,
    );
    const trigger = screen.getByRole("button", { name: /workspace: General/i });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
      new DOMRect(24, 640, 163, 28),
    );
    expect(trigger.getBoundingClientRect().width).toBe(163);

    fireEvent.click(trigger);
    const menu = await screen.findByRole("menu", { name: "Workspace" });
    expect(menu.style.width).toBe("163px");
    expect(menu.style.left).toBe("24px");
  });

  it("gives selected and unselected option names the same box", async () => {
    render(
      <WorkspacePicker
        workspaces={WORKSPACES}
        currentWorkspace="general"
        totalTaskCount={6}
        onSelectWorkspace={() => undefined}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /workspace: General/i }));
    const menu = await screen.findByRole("menu", { name: "Workspace" });
    const general = within(menu).getByRole("menuitemradio", { name: /General, 4 tasks/i });
    const release = within(menu).getByRole("menuitemradio", { name: /Release, 2 tasks/i });

    expect(general).toHaveAttribute("aria-checked", "true");
    expect(release).toHaveAttribute("aria-checked", "false");

    const nameBox = (option: HTMLElement): DOMRect =>
      option.querySelector(".workspace-picker-option-name")!.getBoundingClientRect();
    const selectedName = nameBox(general);
    const otherName = nameBox(release);
    expect(selectedName.left).toBe(otherName.left);
    expect(selectedName.width).toBe(otherName.width);

    // The check trails the count rather than leading the name.
    const order = Array.from(general.children).map((child) => child.className);
    expect(order).toEqual([
      "workspace-picker-option-name truncate",
      "workspace-picker-option-count tabular",
      "workspace-picker-check",
    ]);
    expect(general.querySelector(".workspace-picker-check svg")).not.toBeNull();
    expect(release.querySelector(".workspace-picker-check svg")).toBeNull();
  });

  it("keeps the name column first and the check last without a left gutter", () => {
    const option = ruleBody(".workspace-picker-option");
    expect(option).toContain("grid-template-columns: minmax(0, 1fr) auto 14px");
    // Border + menu padding + option padding = the trigger's border + padding.
    expect(option).toContain("padding: 0 4px");
    expect(ruleBody(".workspace-picker-check")).toContain("justify-content: flex-end");
  });

  it("holds the shared 220px minimum width the menu mirrors, clamped on phones", () => {
    const trigger = ruleBody(".workspace-picker-trigger");
    expect(trigger).toContain("min-width: 220px");
    expect(trigger).toContain("max-width: 260px");

    const phone = ruleBody("  .workspace-picker-trigger");
    expect(phone).toContain("min-width: min(220px, calc(100vw - 92px))");
    expect(phone).toContain("max-width: min(260px, calc(100vw - 92px))");
  });
});
