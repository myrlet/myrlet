import { describe, expect, it } from "vitest";

import type { ActivityItem } from "../../api/types";
import { groupActivityItems } from "./activityGrouping";

function reasoning(seq: number): ActivityItem {
  return { seq, kind: "reasoning", data: { status: "completed" } };
}

function command(seq: number): ActivityItem {
  return {
    seq,
    kind: "command",
    data: { status: "completed", command: `cmd ${seq}` },
  };
}

function fileRead(seq: number, path: string): ActivityItem {
  return { seq, kind: "fileRead", data: { status: "completed", path } };
}

/** Every input item still appears exactly once, so grouping never changes counts. */
function flatten(entries: ReturnType<typeof groupActivityItems>): number[] {
  return entries.flatMap((entry) =>
    entry.type === "group" ? entry.items.map((item) => item.seq) : [entry.item.seq],
  );
}

describe("groupActivityItems", () => {
  it("groups adjacent reasoning blocks but keeps each block identifiable", () => {
    const items = [reasoning(0), reasoning(1), command(2)];
    const entries = groupActivityItems(items);
    expect(entries).toHaveLength(2);
    expect(entries[0]).toMatchObject({
      type: "group",
      kind: "reasoning",
    });
    if (entries[0].type === "group") {
      expect(entries[0].items.map((item) => item.seq)).toEqual([0, 1]);
    }
    expect(entries[1]).toMatchObject({ type: "single" });
    expect(flatten(entries)).toEqual([0, 1, 2]);
  });

  it("a command between reasoning blocks breaks the visual group", () => {
    const entries = groupActivityItems([reasoning(0), command(1), reasoning(2)]);
    expect(entries.map((entry) => entry.type)).toEqual(["single", "single", "single"]);
  });

  it("groups three or more consecutive reads of one file and leaves shorter runs alone", () => {
    const three = groupActivityItems([
      fileRead(0, "a"),
      fileRead(1, "a"),
      fileRead(2, "a"),
    ]);
    expect(three).toHaveLength(1);
    expect(three[0]).toMatchObject({ type: "group", kind: "fileRead" });

    const two = groupActivityItems([fileRead(0, "a"), fileRead(1, "a")]);
    expect(two.map((entry) => entry.type)).toEqual(["single", "single"]);
  });

  it("preserves API order and item counts regardless of grouping", () => {
    const items = [
      reasoning(0),
      reasoning(1),
      command(2),
      fileRead(3, "a"),
      fileRead(4, "a"),
      fileRead(5, "a"),
      command(6),
    ];
    expect(flatten(groupActivityItems(items))).toEqual([0, 1, 2, 3, 4, 5, 6]);
  });
});
