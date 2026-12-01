/**
 * Relationship counting is Board-independent: the status bar reports one number
 * whether the Board is mounted or the List is showing, so leaving the Board can
 * never leave a stale count behind.
 */

import { describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../../api/types";
import { countTaskRelations } from "../../components/workAtlasLayout";
import { taskSummary } from "../support/fixtures";

function summary(
  overrides: Partial<SnapshotTaskSummary> & { id: string },
): SnapshotTaskSummary {
  return taskSummary(overrides);
}

describe("countTaskRelations", () => {
  it("counts the three Hub relations once each when both endpoints are present", () => {
    const root = summary({ id: "root" });
    const child = summary({ id: "child", parentTaskId: "root", rootTaskId: "root", depth: 2 });
    const dep = summary({ id: "dep", dependencies: ["root"] });
    const retry = summary({ id: "retry", sourceTaskId: "root" });

    // parent + dependency + source
    expect(countTaskRelations([root, child, dep, retry])).toBe(3);
  });

  it("ignores relations whose other endpoint is outside the set, and duplicates", () => {
    const root = summary({ id: "root" });
    const child = summary({ id: "child", parentTaskId: "root", rootTaskId: "root", depth: 2 });
    // Two dependency edges naming the same target count once.
    const dep = summary({ id: "dep", dependencies: ["root", "root", "missing"] });
    const orphan = summary({ id: "orphan", parentTaskId: "absent", depth: 2 });

    // parent: root→child. dependency: root→dep. (orphan's parent is absent.)
    expect(countTaskRelations([root, child, dep, orphan])).toBe(2);
    // Filtering to a subset drops the edges that cross the boundary.
    expect(countTaskRelations([child])).toBe(0);
    expect(countTaskRelations([])).toBe(0);
  });
});
