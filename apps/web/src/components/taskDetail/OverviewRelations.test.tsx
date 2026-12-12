/** Bounded reads must state that they are bounded. */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { makeSnapshot, makeTaskRecord, makeTree } from "../../test/fixtures";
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

  it("hides the section for a complete read with no relations", () => {
    const task = makeTaskRecord("task-1");
    render(
      <Relations task={task} tree={makeTree("task-1", [task])} />,
    );
    expect(screen.queryByRole("region", { name: "Relations" })).toBeNull();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("finds a downstream sibling root from the Snapshot when the tree is root-scoped", () => {
    const dependency = makeTaskRecord("AAAAAA0000000001", {
      status: "finished",
    });
    render(
      <Relations
        task={dependency}
        tree={makeTree("AAAAAA0000000001", [dependency])}
        snapshotTasks={[
          makeSnapshot("AAAAAA0000000001", { status: "finished" }),
          makeSnapshot("BBBBBB0000000002", {
            status: "queued",
            title: "Build after publish",
            dependencies: ["AAAAAA0000000001"],
          }),
        ]}
      />,
    );

    expect(screen.queryByText(/Standalone task/i)).toBeNull();
    expect(screen.getByText("Downstream (1)")).toBeTruthy();
    expect(screen.getByText("Build after publish")).toBeTruthy();
    expect(screen.queryAllByText("Upstream dependencies")).toHaveLength(0);
  });

  it("does not claim standalone when the Snapshot page is bounded", () => {
    const task = makeTaskRecord("CCCCCC0000000003");
    render(
      <Relations
        task={task}
        tree={makeTree("CCCCCC0000000003", [task])}
        snapshotTasks={[makeSnapshot("CCCCCC0000000003")]}
        snapshotTruncated
      />,
    );
    expect(screen.queryByText(/Standalone task/i)).toBeNull();
    expect(screen.getByRole("status").textContent).toContain("Snapshot page is bounded");
  });

  it("holds the relations area while the tree read is pending", () => {
    const task = makeTaskRecord("DDDDDD0000000004");
    render(<Relations task={task} tree={null} loading />);
    expect(screen.getByText("Loading related Tasks…")).toBeTruthy();
    expect(screen.queryByText(/Standalone task/i)).toBeNull();
  });
});
