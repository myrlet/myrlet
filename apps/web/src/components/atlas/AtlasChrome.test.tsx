import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { makeSnapshot } from "../../test/fixtures";
import { AtlasEmptyBoard, AtlasEmptyScope } from "./AtlasChrome";

const snapshot = { tasks: [], workers: [], tasksTruncated: false, totalTasks: 0, generatedAtMs: 1 };
const scope = { currentSpace: "general", connected: true, snapshot, catalogReady: true, showAllSpaces: vi.fn() };
const board = <AtlasEmptyBoard activeStatusLabel={null} showAll={false} onClearFilter={vi.fn()} />;

afterEach(cleanup);

it("reserves the empty illustration for a known, current empty scope", () => {
  const view = render(<AtlasEmptyScope value={{ ...scope, snapshot: null }}>{board}</AtlasEmptyScope>);
  expect(screen.getByText("Loading Tasks…")).toBeTruthy();
  expect(view.container.querySelector("svg")).toBeNull();
  view.rerender(<AtlasEmptyScope value={scope}>{board}</AtlasEmptyScope>);
  expect(screen.getByText("No Tasks in this Space")).toBeTruthy();
  expect(view.container.querySelector('svg[aria-hidden="true"]')).toBeTruthy();
  view.rerender(<AtlasEmptyScope value={{ ...scope, connected: false }}>{board}</AtlasEmptyScope>);
  expect(view.container.querySelector("svg")).toBeNull();
  expect(screen.getByText(/current Task count is unknown/)).toBeTruthy();
  view.rerender(<AtlasEmptyScope value={{ ...scope, currentSpace: null }}>{board}</AtlasEmptyScope>);
  expect(screen.getByText("No Space selected")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "View all Tasks" }));
  expect(scope.showAllSpaces).toHaveBeenCalledOnce();
});

it("does not infer an empty Space from a truncated global snapshot", () => {
  const partial = { ...snapshot, tasks: [makeSnapshot("a", { spaceId: "other" })], totalTasks: 501, tasksTruncated: true };
  const view = render(<AtlasEmptyScope value={{ ...scope, snapshot: partial }}>{board}</AtlasEmptyScope>);
  expect(screen.getByText("No Tasks loaded for this Space")).toBeTruthy();
  expect(screen.getByText("1 of 501 Tasks loaded across Spaces.")).toBeTruthy();
  expect(view.container.querySelector("svg")).toBeNull();
});
