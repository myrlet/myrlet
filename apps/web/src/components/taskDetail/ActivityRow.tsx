/**
 * Activity timeline rows: one compact row per captured item, a tool icon for a
 * call's kind, a red left border for a reported error, and an accordion that
 * reveals the complete stored input and output with Copy actions.
 *
 * Expansion is keyed by `seq`, so a re-read that corrects the same item keeps
 * the row open and the reader's focus where they left it.
 */

import { useCallback } from "react";
import { ChevronRight, Copy } from "lucide-react";

import type { ActivityItem } from "../../api/types";
import {
  activityLabel,
  firstLine,
  missingOutputNote,
  preview,
  reportedError,
  toolIcon,
  toolStatusLabel,
} from "./activityFacts";

/* --------------------------------------------------------------------- */
/* Timeline rows                                                          */
/* --------------------------------------------------------------------- */

interface IoBlockProps {
  readonly label: string;
  readonly text: string;
  readonly onCopy: () => void;
}

/** One complete stored value, wrapped for narrow panes and scrollable when tall. */
function IoBlock({ label, text, onCopy }: IoBlockProps) {
  return (
    <div className="activity-io">
      <div className="activity-io-head">
        <span className="activity-io-label">{label}</span>
        <button
          type="button"
          className="button button-sm button-ghost activity-io-copy"
          onClick={onCopy}
          title={`Copy tool ${label}`}
        >
          <Copy size={11} strokeWidth={1.75} aria-hidden="true" />
          <span>Copy</span>
        </button>
      </div>
      <pre className="activity-io-value" tabIndex={0}>
        {text}
      </pre>
    </div>
  );
}

interface ActivityRowProps {
  readonly item: ActivityItem;
  readonly expanded: boolean;
  readonly onToggle: (seq: number) => void;
  readonly onCopyText: (label: string, text: string) => void;
}

export function ActivityRow({ item, expanded, onToggle, onCopyText }: ActivityRowProps) {
  const text = preview(item.text);
  const statusLabel = toolStatusLabel(item);
  const isTool = item.kind === "toolCall";
  const bodyId = `activity-item-${item.seq}`;
  const summary = isTool ? firstLine(item.input) : null;
  const missing = missingOutputNote(item);
  const toggle = useCallback(() => onToggle(item.seq), [item.seq, onToggle]);
  const copyInput = useCallback(
    () => onCopyText(`tool ${activityLabel(item)} input`, item.input ?? ""),
    [item, onCopyText],
  );
  const copyOutput = useCallback(
    () => onCopyText(`tool ${activityLabel(item)} output`, item.output ?? ""),
    [item, onCopyText],
  );
  const ToolIcon = toolIcon(item.name);

  return (
    <li
      className="activity-row"
      data-kind={item.kind}
      data-status={item.status ?? undefined}
      data-error={item.isError === true ? "true" : undefined}
      data-expanded={isTool ? expanded : undefined}
    >
      <div className="activity-row-head">
        {isTool ? (
          <ToolIcon size={13} strokeWidth={1.75} aria-hidden="true" />
        ) : null}
        <span className="activity-seq mono tabular" title={`Sequence ${item.seq}`}>
          {item.seq}
        </span>
        {isTool ? (
          <button
            type="button"
            className="activity-toggle"
            aria-expanded={expanded}
            aria-controls={bodyId}
            onClick={toggle}
            title={expanded ? "Hide the full input and output" : "Show the full input and output"}
          >
            <ChevronRight size={12} aria-hidden="true" className="activity-chevron" />
            <span className="activity-kind">{activityLabel(item)}</span>
            {summary === null ? null : (
              <span className="activity-row-preview" aria-hidden="true">
                {summary}
              </span>
            )}
            <span className="visually-hidden">
              {expanded ? " — hide full input and output" : " — show full input and output"}
            </span>
          </button>
        ) : (
          <span className="activity-kind">{activityLabel(item)}</span>
        )}
        {statusLabel === null ? null : (
          <span
            className="activity-status"
            data-status={item.status ?? undefined}
            title={
              reportedError(item)
                ? "The Harness reported this tool call as an error; Activity is not a Task verdict."
                : undefined
            }
          >
            {statusLabel}
          </span>
        )}
        {reportedError(item) ? (
          <span
            className="activity-status"
            data-status="error"
            title="The Harness reported this tool call as an error; Activity is not a Task verdict."
          >
            Reported error
          </span>
        ) : null}
      </div>

      {isTool ? (
        expanded ? (
          <div className="activity-row-body" id={bodyId}>
            {item.input == null ? (
              <p className="activity-io-missing">No input was captured for this call.</p>
            ) : (
              <IoBlock label="input" text={item.input} onCopy={copyInput} />
            )}
            {item.output == null ? (
              missing === null ? null : <p className="activity-io-missing">{missing}</p>
            ) : (
              <IoBlock label="output" text={item.output} onCopy={copyOutput} />
            )}
          </div>
        ) : null
      ) : (
        text === null ? null : <p className="activity-text">{text}</p>
      )}
    </li>
  );
}
