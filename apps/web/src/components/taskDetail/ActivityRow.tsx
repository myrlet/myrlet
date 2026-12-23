/**
 * Activity timeline row dispatcher: one dense row per captured item, selected by `kind`.
 *
 * Expansion is keyed by `seq`, so a re-read that corrects the same item keeps the row open and
 * the reader's focus where they left it. The row renders only normalized fields; it never
 * inspects raw Harness JSON. An `isError` report stays on its owning call, and an interrupted
 * item visibly remains `incomplete`.
 */

import { memo, useCallback } from "react";

import type { ActivityItem } from "../../api/types";
import { activityDurationMs } from "../../model/activityTiming";
import {
  activityLabel,
  activityPreview,
  activityStatusLabel,
  isBackgroundTaskError,
  isToolError,
  itemStatus,
  reportedError,
} from "./activityFacts";
import { formatDurationMs } from "../../format";
import { ActivityBody } from "./activity/ActivityBody";
import { ActivityDuration, RowHeader } from "./activity/rowParts";

interface ActivityRowProps {
  readonly item: ActivityItem;
  readonly expanded: boolean;
  readonly located?: boolean;
  readonly onToggle: (seq: number) => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onShowContext?: (seq: number) => void;
  readonly onOpenWide?: (seq: number) => void;
  /** The reported native parent is visible above this row. Indentation only. */
  readonly nativeChild?: boolean;
  /** One shared reported-duration scale for the row's Round. */
  readonly durationReferenceMs?: number;
}

/** Whether this kind has anything behind a toggle. */
export function isExpandable(item: ActivityItem): boolean {
  switch (item.kind) {
    case "lifecycle":
      return false;
    case "reasoning":
      // A reasoning block with only metadata is still worth expanding: the body explicitly
      // states when neither emitted text nor a provider summary was supplied.
      return true;
    case "message":
      return item.data.text !== "";
    case "error":
      return item.data.text !== "";
    case "output":
      return item.data.text !== "";
    default:
      return true;
  }
}

export const ActivityRow = memo(function ActivityRow({
  item,
  expanded,
  located,
  onToggle,
  onCopyText,
  onShowContext,
  onOpenWide,
  nativeChild = false,
  durationReferenceMs,
}: ActivityRowProps) {
  const status = itemStatus(item);
  const statusLabel = activityStatusLabel(item);
  const isError = reportedError(item);
  const errorKind =
    item.kind === "error"
      ? "harness"
      : isToolError(item)
        ? "tool"
        : isBackgroundTaskError(item)
          ? "background"
          : null;
  const expandable = isExpandable(item);
  const bodyId = `activity-item-${item.seq}`;
  const preview = activityPreview(item, { omitDuration: true });
  const toggle = useCallback(() => onToggle(item.seq), [item.seq, onToggle]);
  const durationMs = activityDurationMs(item);
  const durationLabel = formatDurationMs(durationMs);
  const trailing = durationLabel == null ? null : (
    <ActivityDuration ms={durationMs} referenceMs={durationReferenceMs} />
  );

  return (
    <li
      className="raw-logs activity-row"
      data-seq={item.seq}
      data-source-round={item.roundNumber}
      aria-current={located || undefined}
      data-kind={item.kind}
      data-status={status ?? undefined}
      data-error={isError ? "true" : undefined}
      data-expanded={expanded ? "true" : undefined}
      data-native-child={nativeChild ? "true" : undefined}
    >
      <RowHeader
        seq={item.seq}
        timestampMs={item.timestampMs}
        receivedAtMs={item.receivedAtMs}
        label={activityLabel(item)}
        preview={preview}
        statusLabel={statusLabel}
        status={status}
        errorKind={errorKind}
        durationLabel={durationLabel}
        expandable={expandable}
        expanded={expanded}
        bodyId={bodyId}
        kind={item.kind}
        input={item.kind === "toolCall" ? item.data.input : undefined}
        roundNumber={item.roundNumber}
        trailing={trailing}
        onToggle={toggle}
      />

      {expanded && isError && onShowContext && (
        <button type="button" className="activity-context-button" onClick={() => onShowContext(item.seq)}>
          View surrounding records
        </button>
      )}

      {expanded && expandable ? (
        <div id={bodyId}>
          <ActivityBody item={item} onCopyText={onCopyText} onOpenWide={onOpenWide} />
        </div>
      ) : null}
    </li>
  );
});
