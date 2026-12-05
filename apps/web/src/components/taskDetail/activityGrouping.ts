/** Pure Activity grouping: presentation only, never changes `seq`, counts or pagination. */

import type { ActivityItem } from "../../api/types";
import { isOmitted } from "../../api/types";
import { basename } from "./activityFacts";

export type ActivityGroupKind = "reasoning" | "fileRead";

export type ActivityTimelineEntry =
  | { readonly type: "single"; readonly item: ActivityItem }
  | {
      readonly type: "group";
      readonly items: readonly ActivityItem[];
      readonly kind: ActivityGroupKind;
      readonly label: string;
      readonly target: string | null;
    };

/**
 * Collapse adjacent reasoning blocks and repeated reads of one file. A message, command or
 * any other intervening item breaks the group, so the visual order still matches `seq`.
 */
export function groupActivityItems(items: readonly ActivityItem[]): ActivityTimelineEntry[] {
  const result: ActivityTimelineEntry[] = [];
  let index = 0;
  while (index < items.length) {
    const item = items[index];

    if (item.kind === "reasoning") {
      const group = [item];
      let cursor = index + 1;
      while (cursor < items.length) {
        const next = items[cursor];
        if (next.kind !== "reasoning") break;
        group.push(next);
        cursor += 1;
      }
      // A single reasoning block stays a normal row; adjacent blocks group.
      if (group.length >= 2) {
        result.push({
          type: "group",
          items: group,
          kind: "reasoning",
          label: "Reasoning",
          target: null,
        });
        index = cursor;
        continue;
      }
    }

    if (item.kind === "fileRead") {
      const group = [item];
      let cursor = index + 1;
      while (cursor < items.length) {
        const next = items[cursor];
        if (next.kind !== "fileRead") break;
        group.push(next);
        cursor += 1;
      }
      if (group.length >= 3) {
        result.push({
          type: "group",
          items: group,
          kind: "fileRead",
          label: "Read",
          target: groupTarget(group),
        });
        index = cursor;
        continue;
      }
    }

    result.push({ type: "single", item });
    index += 1;
  }
  return result;
}

/** Up to two distinct basenames plus a remainder count, for a compact group summary. */
export function groupTarget(items: readonly ActivityItem[]): string | null {
  const names = Array.from(
    new Set(
      items
        .map((item) =>
          item.kind === "fileRead" && !isOmitted(item.data) ? item.data.path : null,
        )
        .filter((path): path is string => typeof path === "string")
        .map((path) => basename(path)),
    ),
  );
  if (names.length === 0) return null;
  const head = names.slice(0, 2).join(", ");
  return names.length > 2 ? `${head} +${names.length - 2}` : head;
}
