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
import {
  activityLabel,
  activityPreview,
  activityStatusLabel,
  isBackgroundTaskError,
  isToolError,
  itemStatus,
  reportedError,
} from "./activityFacts";
import { ActivityBody } from "./activity/ActivityBody";
import { ActivitySource, RowHeader } from "./activity/rowParts";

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
  readonly sourceChanged?: boolean;
}

function formatActivityDuration(durationMs: number | null | undefined): string | null {
  if (durationMs == null || !Number.isFinite(durationMs) || durationMs < 0) return null;
  if (durationMs < 1000) return `${Math.round(durationMs)}ms`;
  const totalSec = durationMs / 1000;
  if (totalSec < 60) return `${totalSec < 10 ? totalSec.toFixed(1) : Math.round(totalSec)}s`;
  const mins = Math.floor(totalSec / 60);
  const secs = Math.round(totalSec % 60);
  return secs > 0 ? `${mins}m ${secs}s` : `${mins}m`;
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
  sourceChanged,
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
  const preview = activityPreview(item);
  const toggle = useCallback(() => onToggle(item.seq), [item.seq, onToggle]);

  let trailing = null;
  if (!expanded && (item.kind === "toolCall" || item.kind === "backgroundTask")) {
    const durationLabel = formatActivityDuration(item.data.durationMs);
    if (durationLabel !== null) {
      trailing = (
        <span className="activity-trailing-group mono tabular" data-instant={item.data.durationMs === 0 || undefined}>
          <span className="activity-duration-badge">{durationLabel}</span>
        </span>
      );
    }
  }

  return (
    <li
      className="raw-logs activity-row"
      data-seq={item.seq}
      data-source-round={item.roundNumber}
      data-source-change={sourceChanged || undefined}
      aria-current={located || undefined}
      data-kind={item.kind}
      data-status={status ?? undefined}
      data-error={isError ? "true" : undefined}
      data-expanded={expanded ? "true" : undefined}
      data-native-child={nativeChild ? "true" : undefined}
    >
      {sourceChanged && <ActivitySource round={item.roundNumber} />}
      <RowHeader
        seq={item.seq}
        timestampMs={item.timestampMs}
        receivedAtMs={item.receivedAtMs}
        label={activityLabel(item)}
        preview={preview}
        statusLabel={statusLabel}
        status={status}
        errorKind={errorKind}
        expandable={expandable}
        expanded={expanded}
        bodyId={bodyId}
        kind={item.kind}
        input={item.kind === "toolCall" ? item.data.input : undefined}
        roundNumber={item.roundNumber}
        trailing={trailing}
        onToggle={toggle}
      />

      {isError && onShowContext && (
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
