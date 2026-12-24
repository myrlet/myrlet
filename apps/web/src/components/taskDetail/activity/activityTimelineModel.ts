import type { ActivityItem } from "../../../api/types";
import type { ActivityFilter } from "../../../model/activityFilters";
import { isMetadataOnlyReasoning, reportedError, toolCategory } from "../activityFacts";
import { plainTurn } from "./activityGroups";
import type { TimelineEntry } from "./ActivityRounds";

/**
 * Group only complete, observed native turn spans. A missing boundary, a second
 * start, or conflicting native IDs leaves those rows directly under the Round.
 */
export function computeNativeChildren(
  items: readonly ActivityItem[],
  shownItems: readonly ActivityItem[],
  groupNative: boolean,
): ReadonlySet<number> {
  const children = new Set<number>();
  if (!groupNative) return children;
  const visible = new Set(shownItems.map((item) => item.seq));
  let start: ActivityItem | null = null;
  let entries: number[] = [];
  for (const item of items) {
    if (item.parentSeq != null && item.parentSeq < item.seq && visible.has(item.parentSeq)) {
      children.add(item.seq);
    }
    if (item.kind === "lifecycle" && item.data.scope === "turn") {
      if (item.data.phase === "start") {
        start = item;
      } else {
        if (
          start &&
          visible.has(start.seq) &&
          visible.has(item.seq) &&
          (start.sourceId == null || item.sourceId == null || start.sourceId === item.sourceId)
        ) {
          for (const seq of entries) children.add(seq);
        }
        start = null;
      }
      entries = [];
    } else if (start !== null) {
      entries.push(item.seq);
    }
  }
  return children;
}

/**
 * Collapse repeated successful reads and shell calls, metadata-only reasoning,
 * and routine turn boundaries. Nonempty reasoning keeps its own row, and an
 * intervening action, message, or nonempty block ends the group.
 */
export function buildTimelineEntries({
  shownItems,
  trimmedQuery,
  groupNative,
  focusSeq,
  filter,
}: {
  readonly shownItems: readonly ActivityItem[];
  readonly trimmedQuery: string;
  readonly groupNative: boolean;
  readonly focusSeq: number | null;
  readonly filter: ActivityFilter;
}): TimelineEntry[] {
  const out: TimelineEntry[] = [];
  for (const [index, item] of shownItems.entries()) {
    const previous = shownItems[index - 1];
    const sourceChanged = index > 0 && (previous.roundNumber ?? null) !== (item.roundNumber ?? null);
    if (
      !trimmedQuery &&
      !groupNative &&
      !sourceChanged &&
      previous &&
      item.roundNumber != null &&
      item.seq === previous.seq + 1 &&
      plainTurn(previous, "end") &&
      plainTurn(item, "start") &&
      focusSeq !== previous.seq &&
      focusSeq !== item.seq
    ) {
      out[out.length - 1] = { kind: "turnBoundary", items: [previous, item] };
      continue;
    }
    if (
      !trimmedQuery &&
      !sourceChanged &&
      previous &&
      previous.kind === "toolCall" &&
      item.kind === "toolCall" &&
      previous.data.name.toLowerCase() === item.data.name.toLowerCase() &&
      previous.parentSeq === item.parentSeq &&
      !reportedError(previous) &&
      !reportedError(item) &&
      previous.data.status === "completed" &&
      item.data.status === "completed"
    ) {
      const name = toolCategory(item.data);
      const last = out.at(-1);
      if ((name === "read" || name === "shell") && toolCategory(previous.data) === name && last) {
        if (filter === "key" && last.kind === name && last.items.length >= 20) {
          out.push({ kind: "single", item });
        } else if (last.kind === name) {
          last.items.push(item);
        } else {
          out[out.length - 1] = { kind: name, items: [previous, item] };
        }
        continue;
      }
    }
    if (!sourceChanged && isMetadataOnlyReasoning(item)) {
      const last = out.at(-1);
      if (last?.kind === "reasoningGroup") {
        last.items.push(item);
        continue;
      }
      if (last?.kind === "single" && isMetadataOnlyReasoning(last.item)) {
        out[out.length - 1] = { kind: "reasoningGroup", items: [last.item, item] };
        continue;
      }
    }
    out.push({ kind: "single", item });
  }
  return out;
}
