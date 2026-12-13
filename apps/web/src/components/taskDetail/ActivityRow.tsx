/**
 * Activity timeline row dispatcher: one dense row per captured item, selected by `kind`.
 *
 * Expansion is keyed by `seq`, so a re-read that corrects the same item keeps the row open and
 * the reader's focus where they left it. The row renders only normalized fields; it never
 * inspects raw Harness JSON. An `isError` report stays on its owning call, and an interrupted
 * item visibly remains `incomplete`.
 */

import { useCallback } from "react";

import type { ActivityItem } from "../../api/types";
import { isOmitted } from "../../api/types";
import {
  activityIcon,
  activityLabel,
  activityPreview,
  activityStatusLabel,
  commandOutput,
  firstLine,
  isToolError,
  itemStatus,
  reportedError,
} from "./activityFacts";
import { ActivityBody } from "./activity/ActivityBody";
import { RowHeader } from "./activity/rowParts";

interface ActivityRowProps {
  readonly item: ActivityItem;
  readonly expanded: boolean;
  readonly fresh?: boolean;
  readonly onToggle: (seq: number) => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onShowContext?: (seq: number) => void;
  readonly onOpenWide?: (seq: number) => void;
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
      return !isOmitted(item.data);
    case "message":
      return !isOmitted(item.data) && item.data.text !== "";
    case "error":
      return !isOmitted(item.data) && item.data.text !== "";
    default:
      return true;
  }
}

/** First-line error preview for a collapsed error-carrying row. */
function errorSummary(item: ActivityItem): string {
  if (isOmitted(item.data)) return "Content omitted (too large).";
  switch (item.kind) {
    case "error":
      return firstLine(item.data.text) ?? "Error content not recorded";
    case "command":
      return (
        firstLine(commandOutput(item.data)) ??
        firstLine(item.data.command) ??
        "Output not recorded"
      );
    case "toolCall":
      return firstLine(item.data.output) ?? "Output not recorded";
    case "fileChange":
      return firstLine(item.data.progress) ?? "File operation reported an error";
    default:
      return "Output not recorded";
  }
}

export function ActivityRow({
  item,
  expanded,
  fresh = false,
  onToggle,
  onCopyText,
  onShowContext,
  onOpenWide,
}: ActivityRowProps) {
  const status = itemStatus(item);
  const statusLabel = activityStatusLabel(item);
  const isError = reportedError(item);
  const errorKind =
    item.kind === "error" ? "harness" : isToolError(item) ? "tool" : null;
  const expandable = isExpandable(item);
  const bodyId = `activity-item-${item.seq}`;
  const Icon = activityIcon(item);
  const toggle = useCallback(() => onToggle(item.seq), [item.seq, onToggle]);

  let trailing = null;
  if (!expanded && !isOmitted(item.data)) {
    if (item.kind === "fileChange") {
      let added = 0;
      let removed = 0;
      let hasAny = false;
      for (const file of item.data.files) {
        if (file.addedLines != null) {
          added += file.addedLines;
          hasAny = true;
        }
        if (file.deletedLines != null) {
          removed += file.deletedLines;
          hasAny = true;
        }
      }
      if (hasAny) {
        trailing = (
          <span className="activity-file-counts mono tabular">
            {added > 0 ? <span className="activity-diff-add">+{added}</span> : null}
            {removed > 0 ? <span className="activity-diff-del">-{removed}</span> : null}
          </span>
        );
      }
    } else if (item.kind === "command" || item.kind === "toolCall" || item.kind === "backgroundTask") {
      const durationLabel = formatActivityDuration(item.data.durationMs);
      const exitCode =
        item.kind === "command" && item.data.exitCode != null && item.data.exitCode !== 0
          ? item.data.exitCode
          : null;
      if (exitCode !== null || durationLabel !== null) {
        trailing = (
          <span className="activity-trailing-group mono tabular">
            {exitCode !== null ? (
              <span className="activity-exit-badge" data-ok="false">
                exit {exitCode}
              </span>
            ) : null}
            {durationLabel !== null ? (
              <span className="activity-duration-badge">{durationLabel}</span>
            ) : null}
          </span>
        );
      }
    }
  }

  return (
    <li
      className="raw-logs activity-row"
      data-seq={item.seq}
      data-kind={item.kind}
      data-status={status ?? undefined}
      data-error={isError ? "true" : undefined}
      data-expanded={expanded ? "true" : undefined}
      data-fresh={fresh ? "true" : undefined}
    >
      <RowHeader
        seq={item.seq}
        timestampMs={item.timestampMs}
        label={activityLabel(item)}
        preview={activityPreview(item)}
        statusLabel={statusLabel}
        status={status}
        errorKind={errorKind}
        expandable={expandable}
        expanded={expanded}
        bodyId={bodyId}
        icon={<Icon size={13} strokeWidth={1.75} aria-hidden="true" />}
        trailing={trailing}
        onToggle={toggle}
      />

      {isError && !expanded && (errorKind === "harness" || onShowContext !== undefined) ? (
        <p className="activity-error-preview">
          <span className="activity-error-output">{errorSummary(item)}</span>
          {onShowContext === undefined ? null : (
            <button
              type="button"
              className="activity-context-button"
              onClick={() => onShowContext(item.seq)}
            >
              View surrounding records
            </button>
          )}
        </p>
      ) : null}

      {expanded && expandable ? (
        <div id={bodyId}>
          <ActivityBody item={item} onCopyText={onCopyText} onOpenWide={onOpenWide} />
        </div>
      ) : null}
    </li>
  );
}
