/**
 * UI-05: `subtree` counts include the Task itself, while the UI sentences say
 * "descendants". The shared projection subtracts exactly one bucket for the
 * Task's own status and never goes negative on a torn read.
 */

import { describe, expect, it } from "vitest";

import { descendantCounts, descendantUnfinishedCount } from "./subtree";

const SUBTREE = {
  total: 4,
  draft: 0,
  held: 1,
  queued: 2,
  dispatched: 1,
  finished: 0,
  cancelled: 0,
};

describe("descendantCounts", () => {
  it("subtracts the Task's own status bucket", () => {
    expect(descendantCounts(SUBTREE, "queued")).toEqual({
      total: 3,
      draft: 0,
      held: 1,
      queued: 1,
      dispatched: 1,
      finished: 0,
      cancelled: 0,
    });
  });

  it("leaves a leaf with no descendants", () => {
    const leaf = {
      total: 1,
      draft: 0,
      held: 0,
      queued: 1,
      dispatched: 0,
      finished: 0,
      cancelled: 0,
    };
    expect(descendantCounts(leaf, "queued")).toEqual({
      total: 0,
      draft: 0,
      held: 0,
      queued: 0,
      dispatched: 0,
      finished: 0,
      cancelled: 0,
    });
    expect(descendantUnfinishedCount(leaf, "queued")).toBe(0);
  });

  it("never reports a negative bucket on an inconsistent read", () => {
    const torn = {
      total: 0,
      draft: 0,
      held: 0,
      queued: 0,
      dispatched: 0,
      finished: 0,
      cancelled: 0,
    };
    expect(descendantCounts(torn, "dispatched")).toEqual({
      total: 0,
      draft: 0,
      held: 0,
      queued: 0,
      dispatched: 0,
      finished: 0,
      cancelled: 0,
    });
  });

  it("counts only unfinished descendants", () => {
    expect(descendantUnfinishedCount(SUBTREE, "queued")).toBe(3);
  });

  it("subtracts a draft Task's own bucket without counting drafts as unfinished", () => {
    const draftTree = {
      total: 2,
      draft: 1,
      held: 0,
      queued: 1,
      dispatched: 0,
      finished: 0,
      cancelled: 0,
    };
    expect(descendantCounts(draftTree, "draft")).toEqual({
      total: 1,
      draft: 0,
      held: 0,
      queued: 1,
      dispatched: 0,
      finished: 0,
      cancelled: 0,
    });
    expect(descendantUnfinishedCount(draftTree, "draft")).toBe(1);
  });
});
