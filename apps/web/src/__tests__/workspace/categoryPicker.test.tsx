import "@testing-library/jest-dom/vitest";

import { readFileSync } from "node:fs";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CategoryPicker } from "../../components/CategoryPicker";

const CATEGORIES = [
  { name: "general", taskCount: 4 },
  { name: "release", taskCount: 2 },
] as const;

const pickerCss = readFileSync("src/styles/category-picker.css", "utf8");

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

describe("CategoryPicker", () => {
  it("uses an accessible custom menu with keyboard navigation, Escape, and focus return", async () => {
    render(
      <CategoryPicker
        categories={CATEGORIES}
        currentCategory="general"
        totalTaskCount={6}
        onSelectCategory={() => undefined}
      />,
    );

    const trigger = screen.getByRole("button", { name: /category: general, 4 tasks/i });
    expect(trigger).toHaveTextContent("CATEGORY");
    expect(trigger).toHaveTextContent("4");
    expect(trigger).toHaveAttribute("aria-haspopup", "menu");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    expect(document.querySelectorAll("select")).toHaveLength(0);

    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    const menu = await screen.findByRole("menu", { name: "Task category" });
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    const allTasks = within(menu).getByRole("menuitemradio", { name: /all tasks, 6 tasks/i });
    const general = within(menu).getByRole("menuitemradio", { name: /general, 4 tasks/i });
    const release = within(menu).getByRole("menuitemradio", { name: /release, 2 tasks/i });
    expect(general).toHaveAttribute("aria-checked", "true");
    expect(document.activeElement).toBe(general);

    fireEvent.keyDown(general, { key: "ArrowDown" });
    expect(document.activeElement).toBe(release);
    fireEvent.keyDown(release, { key: "Home" });
    expect(document.activeElement).toBe(allTasks);
    fireEvent.keyDown(general, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "Task category" })).toBeNull();
    });
    expect(document.activeElement).toBe(trigger);
  });

  it("selects with the pointer, returns focus, and dismisses on an outside press", async () => {
    const selected = vi.fn();
    render(
      <CategoryPicker
        categories={CATEGORIES}
        currentCategory="general"
        totalTaskCount={6}
        onSelectCategory={selected}
      />,
    );
    const trigger = screen.getByRole("button", { name: /category: general/i });

    fireEvent.click(trigger);
    let menu = await screen.findByRole("menu", { name: "Task category" });
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: /release, 2 tasks/i }));
    expect(selected).toHaveBeenCalledWith("release");
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "Task category" })).toBeNull();
    });
    expect(document.activeElement).toBe(trigger);

    fireEvent.click(trigger);
    menu = await screen.findByRole("menu", { name: "Task category" });
    expect(menu).toBeInTheDocument();
    fireEvent.mouseDown(document.body);
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "Task category" })).toBeNull();
    });
  });

  it("matches the menu to the trigger's width instead of widening it", async () => {
    render(
      <CategoryPicker
        categories={CATEGORIES}
        currentCategory="general"
        totalTaskCount={6}
        onSelectCategory={() => undefined}
      />,
    );
    const trigger = screen.getByRole("button", { name: /category: general/i });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
      new DOMRect(24, 640, 163, 28),
    );
    expect(trigger.getBoundingClientRect().width).toBe(163);

    fireEvent.click(trigger);
    const menu = await screen.findByRole("menu", { name: "Task category" });
    expect(menu.style.width).toBe("163px");
    expect(menu.style.left).toBe("24px");
  });

  it("gives selected and unselected option names the same box", async () => {
    render(
      <CategoryPicker
        categories={CATEGORIES}
        currentCategory="general"
        totalTaskCount={6}
        onSelectCategory={() => undefined}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /category: general/i }));
    const menu = await screen.findByRole("menu", { name: "Task category" });
    const general = within(menu).getByRole("menuitemradio", { name: /general, 4 tasks/i });
    const release = within(menu).getByRole("menuitemradio", { name: /release, 2 tasks/i });

    expect(general).toHaveAttribute("aria-checked", "true");
    expect(release).toHaveAttribute("aria-checked", "false");

    const nameBox = (option: HTMLElement): DOMRect =>
      option.querySelector(".category-picker-option-name")!.getBoundingClientRect();
    const selectedName = nameBox(general);
    const otherName = nameBox(release);
    expect(selectedName.left).toBe(otherName.left);
    expect(selectedName.width).toBe(otherName.width);

    // The check trails the count rather than leading the name.
    const order = Array.from(general.children).map((child) => child.className);
    expect(order).toEqual([
      "category-picker-option-name truncate",
      "category-picker-option-count tabular",
      "category-picker-check",
    ]);
    expect(general.querySelector(".category-picker-check svg")).not.toBeNull();
    expect(release.querySelector(".category-picker-check svg")).toBeNull();
  });

  it("keeps the name column first and the check last without a left gutter", () => {
    const option = ruleBody(".category-picker-option");
    expect(option).toContain("grid-template-columns: minmax(0, 1fr) auto 14px");
    // Border + menu padding + option padding = the trigger's border + padding.
    expect(option).toContain("padding: 0 4px");
    expect(ruleBody(".category-picker-check")).toContain("justify-content: flex-end");
  });

  it("holds the shared 220px minimum width the menu mirrors, clamped on phones", () => {
    const trigger = ruleBody(".category-picker-trigger");
    expect(trigger).toContain("min-width: 220px");
    expect(trigger).toContain("max-width: 260px");

    const phone = ruleBody("  .category-picker-trigger");
    expect(phone).toContain("min-width: min(220px, calc(100vw - 92px))");
    expect(phone).toContain("max-width: min(260px, calc(100vw - 92px))");
  });
});
