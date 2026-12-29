import { render } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { makeSnapshot, makeWorker } from "../../test/fixtures";
import { SlotBar } from "./SlotBar";

it("keeps idle claims occupied without repeating task text in the capacity grid", () => {
  const worker = makeWorker("worker", { activeTasks: 1 });
  const assignments = [makeSnapshot("idle", { status: "idle", slotId: "slot-2" })];
  const view = render(<SlotBar worker={worker} assignments={assignments} onSelectTask={vi.fn()} />);
  const slot = view.getByRole("button", { name: /Slot 2 · Idle/ });
  expect(slot.dataset.busy).toBe("idle");
  expect(slot.textContent).toBe("");
  for (const overrides of [{ online: false }, { draining: true }, { inventory: { ...worker.inventory!, slots: 13 } }]) {
    view.rerender(<SlotBar worker={{ ...worker, ...overrides }} assignments={assignments} onSelectTask={vi.fn()} />);
    expect(view.getByRole("meter").getAttribute("aria-valuenow")).toBe("1");
  }
  view.rerender(<SlotBar worker={{ ...worker, inventory: null }} assignments={assignments} />);
  expect(view.container.childElementCount).toBe(0);
});

it("does not present a complete grid when reported claims exceed the slot count", () => {
  const worker = makeWorker("worker", { activeTasks: 3 });
  const assignments = [1, 2].map(n => makeSnapshot(`task${n}`, { slotId: `slot-${n}` }));
  const view = render(<SlotBar worker={worker} assignments={assignments} onSelectTask={vi.fn()} />);
  expect(view.getByRole("meter").hasAttribute("data-continuous")).toBe(true);
  expect(view.queryByRole("button")).toBeNull();
});
