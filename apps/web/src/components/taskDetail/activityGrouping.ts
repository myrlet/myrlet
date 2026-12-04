/** Pure Activity grouping: no React, no transport. */

import type { ActivityItem } from "../../api/types";
import { toolPresentation } from "./activityFacts";

export type ActivityTimelineEntry =
  | { readonly type: "single"; readonly item: ActivityItem }
  | {
      readonly type: "group";
      readonly items: readonly ActivityItem[];
      readonly label: string;
      readonly target: string | null;
      readonly kind: "read" | "edit" | "write";
    };

export function basename(path: string | null): string {
  if (path === null) return "文件";
  const slash = path.lastIndexOf("/");
  return slash >= 0 ? path.slice(slash + 1) : path;
}

export function groupActivityItems(items: readonly ActivityItem[]): ActivityTimelineEntry[] {
  const result: ActivityTimelineEntry[] = [];
  let index = 0;
  while (index < items.length) {
    const item = items[index];
    const tool = item.kind === "toolCall" ? toolPresentation(item) : null;
    if (
      tool !== null &&
      !item.isError &&
      (tool.kind === "read" || tool.kind === "edit" || tool.kind === "write")
    ) {
      const groupItems = [item];
      let cursor = index + 1;
      while (cursor < items.length) {
        const next = items[cursor];
        if (next.kind !== "toolCall" || next.isError) break;
        const nextTool = toolPresentation(next);
        const sameBucket =
          tool.kind === "read"
            ? nextTool.kind === "read"
            : nextTool.kind === tool.kind && nextTool.target === tool.target;
        if (!sameBucket) break;
        groupItems.push(next);
        cursor += 1;
      }
      const minimum = tool.kind === "read" ? 3 : 2;
      if (groupItems.length >= minimum) {
        result.push({
          type: "group",
          items: groupItems,
          label: tool.label,
          target: tool.target,
          kind: tool.kind,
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
