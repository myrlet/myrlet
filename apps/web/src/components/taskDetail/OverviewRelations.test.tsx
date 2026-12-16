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
            dependencies: [{ taskId: "AAAAAA0000000001", condition: "finished" as const }],
          }),
        ]}
      />,
    );

    expect(screen.queryByText(/Standalone task/i)).toBeNull();
    expect(screen.getByText("Downstream")).toBeTruthy();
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

  it("labels a coordination parent with its served group state", () => {
    const child = makeTaskRecord("EEEEEE0000000005", {
      status: "running",
      task: { parentTaskId: "FFFFFF0000000006" },
    });
    render(
      <Relations
        task={child}
        tree={null}
        snapshotTasks={[makeSnapshot("FFFFFF0000000006", { kind: "coordination", status: "active", title: "Release" })]}
      />,
    );
    expect(screen.getByRole("button", { name: "Open parent Task Release · FFFFFF0000000006 (Group active)" })).toBeTruthy();
  });
});

it("keeps finished prerequisites accessible when blockers are already shown", () => {
  const task = makeTaskRecord("held", { status: "held", task: { dependencies: [{ taskId: "wait", condition: "finished" as const }, { taskId: "done", condition: "finished" as const }] },
    blockedBy: [{ taskId: "wait", status: "idle", condition: "finished" as const }] });
  render(<Relations task={task} tree={null} blockersShown snapshotTasks={[
    makeSnapshot("wait", { status: "idle", title: "Already listed" }),
    makeSnapshot("done", { status: "finished", title: "Ready" }),
  ]} />);
  expect(screen.getByText("Other upstream")).toBeTruthy();
  expect(screen.getByText("Ready")).toBeTruthy();
  expect(screen.queryByText("Already listed")).toBeNull();
});

it("preserves the declared idle edge in both directions after an upstream cancellation", () => {
  const upstream = makeTaskRecord("earlier", { status: "cancelled", task: { title: "Review" } });
  const dependencies = [{ taskId: upstream.id, condition: "idle" as const }];
  const next = makeTaskRecord("next", { status: "queued", task: { title: "Summary", dependencies } });
  const tree = makeTree(upstream.id, [upstream, next]);
  const view = render(<Relations task={next} tree={tree} />);
  expect(screen.getByRole("button", { name: /Open upstream Task Review/ }).getAttribute("aria-description"))
    .toBe("Dependency · Idle round or finish");
  view.rerender(<Relations task={upstream} tree={tree} />);
  expect(screen.getByRole("button", { name: /Open downstream Task Summary/ }).getAttribute("aria-description"))
    .toBe("Dependency · Idle round or finish");
});
