/** Bounded reads must state that they are bounded. */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { makeTaskRecord, makeTree } from "../../test/fixtures";
import { Relations } from "./OverviewRelations";

afterEach(cleanup);

describe("Relations completeness", () => {
  it("states that more related Tasks may exist when the tree is truncated", () => {
    const task = makeTaskRecord("task-1");
    render(
      <Relations
        task={task}
        tree={makeTree("task-1", [task], { truncated: true })}
      />,
    );
    expect(screen.getByRole("status").textContent).toContain("bounded relation set");
  });

  it("renders a quiet standalone hint for a complete read with no relations", () => {
    const task = makeTaskRecord("task-1");
    render(
      <Relations task={task} tree={makeTree("task-1", [task])} />,
    );
    expect(screen.getByText(/Standalone task/i)).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();
  });
});
