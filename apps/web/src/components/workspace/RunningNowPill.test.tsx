import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { makeSnapshot } from "../../test/fixtures";
import { RunningNowPill } from "./RunningNowPill";

afterEach(cleanup);

it("keeps compact counts and popover marks specific to the reported task state", () => {
  const tasks = [
    makeSnapshot("held", { status: "held" }),
    makeSnapshot("start", { status: "starting" }),
    makeSnapshot("run", { status: "running" }),
    makeSnapshot("archived", { status: "running", archivedAtMs: 1 }),
  ];
  const view = render(<RunningNowPill tasks={tasks} scope="Work" />);
  const trigger = view.getByRole("button", { name: "Active tasks · 1 running, 1 starting" });
  expect(within(trigger).getAllByRole("img").map(icon => icon.ariaLabel)).toEqual(["Running", "Starting"]);
  fireEvent.click(trigger);
  const panel = within(view.getByRole("dialog", { name: "Active tasks in Work" }));
  expect(panel.getAllByRole("img").map(icon => icon.ariaLabel)).toEqual(["Running", "Starting", "Held"]);
});

it("does not label queued tasks as idle when the snapshot contains both", () => {
  const tasks = [makeSnapshot("queued", { status: "queued" }), makeSnapshot("idle", { status: "idle" })];
  const view = render(<RunningNowPill tasks={tasks} scope="Work" />);
  const trigger = view.getByRole("button", { name: "Active tasks · 1 idle, 1 queued" });
  expect(within(trigger).getAllByText("1")).toHaveLength(2);
  expect(within(trigger).getByRole("img", { name: "Queued" })).toBeTruthy();
});
