/**
 * Activity timeline rows in the compact Raw Logs presentation: one dense row
 * per captured item, messages, errors, and notifications collapsed behind a
 * one-line summary, and a tool call whose accordion reveals the complete stored
 * input and output with Copy actions.
 *
 * Expansion is keyed by `seq`, so a re-read that corrects the same item keeps
 * the row open and the reader's focus where they left it. Every tool keeps both
 * its full input and its full output, and a reported error stays a compact row
 * with its first output line instead of expanding into the timeline by default.
 * Grouping is a native `<details>` and each nested row keeps its `data-seq`, so
 * search, focus and scroll continue to address the same event.
 */

import { useCallback } from "react";
import { AlertCircle, Bell, ChevronRight, Copy, MessageSquare } from "lucide-react";

import type { ActivityItem } from "../../api/types";
import {
  activityErrorSummary,
  activityLabel,
  compactCommandPreview,
  firstLine,
  missingOutputNote,
  reportedError,
  toolIcon,
  toolInputSummary,
  toolStatusLabel,
  toolPresentation,
  targetSummary,
} from "./activityFacts";
import type { ToolPresentation } from "./activityFacts";
import "./raw-logs.css";

/* --------------------------------------------------------------------- */
/* Timeline rows                                                          */
/* --------------------------------------------------------------------- */

interface IoBlockProps {
  readonly label: string;
  readonly text: string;
  readonly copyName: "input" | "output";
  readonly onCopy: () => void;
  readonly onOpenWide?: () => void;
}

/** One complete stored value, wrapped for narrow panes and scrollable when tall. */
function IoBlock({ label, text, copyName, onCopy, onOpenWide }: IoBlockProps) {
  return (
    <div className="activity-io">
      <div className="activity-io-head">
        <span className="activity-io-label">{label}</span>
        <button
          type="button"
          className="button button-sm button-ghost activity-io-copy"
          onClick={onCopy}
          title={`Copy tool ${copyName}`}
        >
          <Copy size={11} strokeWidth={1.75} aria-hidden="true" />
          <span>Copy</span>
        </button>
        {onOpenWide === undefined ? null : (
          <button
            type="button"
            className="button button-sm button-ghost activity-io-wide"
            onClick={onOpenWide}
          >
            宽栏阅读
          </button>
        )}
      </div>
      <pre className="activity-io-value" tabIndex={0}>
        {text}
      </pre>
    </div>
  );
}

function inputLabel(tool: ToolPresentation): string {
  switch (tool.kind) {
    case "bash":
      return "command";
    case "edit":
    case "write":
      return "原始输入";
    default:
      return "input";
  }
}

function outputLabel(tool: ToolPresentation): string {
  switch (tool.kind) {
    case "read":
      return "content";
    case "edit":
    case "write":
      return "已记录结果";
    default:
      return "output";
  }
}

interface ActivityRowProps {
  readonly item: ActivityItem;
  readonly expanded: boolean;
  readonly onToggle: (seq: number) => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onShowContext?: (seq: number) => void;
  readonly onOpenWide?: (seq: number) => void;
}

export function ActivityRow({
  item,
  expanded,
  onToggle,
  onCopyText,
  onShowContext,
  onOpenWide,
}: ActivityRowProps) {
  const statusLabel = toolStatusLabel(item);
  const isTool = item.kind === "toolCall";
  const tool = isTool ? toolPresentation(item) : null;
  const bodyId = `activity-item-${item.seq}`;
  const label = activityLabel(item);
  // The collapsed preview never prints raw serialized input. It shows an
  // explicitly supplied description first, then the known command or file
  // target, then whatever usable field the wire input actually carries (a JSON
  // string command, a path, or a `paths` entry for a tool we do not map).
  const supplied = tool?.description
    ?? (tool?.kind === "bash" ? compactCommandPreview(tool.command) : null)
    ?? (tool !== null && tool.kind !== "unknown" && tool.target !== null
      ? targetSummary(tool.target)
      : null)
    ?? toolInputSummary(item);
  const summary = supplied !== null && supplied !== label ? supplied : null;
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
  const ToolIcon = toolIcon();
  const inputText = tool?.kind === "bash" ? tool.command ?? item.input : item.input;
  const wideOutput =
    tool?.kind === "read" && onOpenWide !== undefined && (item.output?.length ?? 0) >= 1200
      ? () => onOpenWide(item.seq)
      : undefined;
  const isError = reportedError(item);
  const messageToggle = !isTool && item.text != null && item.text !== "";
  // Messages and notifications get an inline preview; Harness errors surface
  // their first line inside the dedicated `.activity-error-preview` below.
  const messagePreview =
    !isTool && item.kind !== "error" ? firstLine(item.text) : null;
  const RowIcon =
    item.kind === "error"
      ? AlertCircle
      : item.kind === "notification"
        ? Bell
        : isTool
          ? ToolIcon
          : MessageSquare;

  return (
    <li
      className="raw-logs activity-row"
      data-seq={item.seq}
      data-kind={item.kind}
      data-status={item.status ?? undefined}
      data-error={isError ? "true" : undefined}
      data-expanded={expanded ? "true" : undefined}
    >
      <div className="activity-row-head">
        <RowIcon size={13} strokeWidth={1.75} aria-hidden="true" />
        <span className="activity-seq mono tabular" title={`Sequence ${item.seq}`}>
          #{String(item.seq).padStart(3, "0")}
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
            <span className="activity-kind">{label}</span>
            {summary === null ? null : (
              <span
                className="activity-row-preview"
                title={summary}
              >
                {summary}
              </span>
            )}
            <span className="visually-hidden">
              {expanded ? " — hide full input and output" : " — show full input and output"}
            </span>
          </button>
        ) : messageToggle ? (
          <button
            type="button"
            className="activity-toggle raw-logs-message-toggle"
            aria-expanded={expanded}
            aria-controls={bodyId}
            onClick={toggle}
            title={expanded ? "Collapse this message" : "Show the full message"}
          >
            <ChevronRight size={12} aria-hidden="true" className="activity-chevron" />
            <span className="activity-kind">{activityLabel(item)}</span>
            {!expanded && messagePreview !== null ? (
              <span className="raw-logs-message-preview" title={messagePreview}>
                {messagePreview}
              </span>
            ) : null}
            <span className="visually-hidden">
              {expanded ? " — collapse the full message" : " — show the full message"}
            </span>
          </button>
        ) : (
          <span className="activity-kind">{activityLabel(item)}</span>
        )}
        {statusLabel === null ||
        reportedError(item) ||
        (!expanded && item.status === "completed") ? null : (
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
        {isError ? (
          <span
            className="activity-status"
            data-status="error"
            title={
              item.kind === "error"
                ? "Harness 上报的运行错误；Activity 不代表任务最终结论。"
                : "Harness 上报该工具调用返回错误；Activity 不代表任务最终结论。"
            }
          >
            {item.kind === "error" ? "Harness 错误" : "工具报告错误"}
          </span>
        ) : null}
      </div>

      {isError && !expanded ? (
        <p className="activity-error-preview">
          <span className="activity-error-output">{activityErrorSummary(item)}</span>
          {onShowContext === undefined ? null : (
            <button
              type="button"
              className="activity-context-button"
              onClick={() => onShowContext(item.seq)}
            >
              查看前后记录
            </button>
          )}
        </p>
      ) : null}

      {isTool ? (
        expanded ? (
          <div className="activity-row-body" id={bodyId}>
            {tool?.kind === "read" ||
            tool?.kind === "edit" ||
            tool?.kind === "write" ? (
              <p className="activity-tool-target">
                <span>
                  {tool.kind === "read"
                    ? "file"
                    : tool.kind === "edit"
                      ? "编辑目标"
                      : "写入目标"}
                </span>
                <span className="mono">{tool.target ?? "路径未记录"}</span>
              </p>
            ) : null}
            {inputText == null || inputText === "" ? (
              <p className="activity-io-missing">No input was captured for this call.</p>
            ) : (
              <IoBlock
                label={inputLabel(tool ?? toolPresentation(item))}
                text={inputText}
                copyName="input"
                onCopy={tool?.kind === "bash" ? () => onCopyText("Command", inputText) : copyInput}
              />
            )}
            {tool?.kind === "bash" && item.input != null && item.input !== inputText && (
              <details className="activity-raw-details"><summary>原始输入</summary>
                <IoBlock label="input" text={item.input} copyName="input" onCopy={copyInput}/>
              </details>
            )}
            {item.output == null ? (
              missing === null ? null : <p className="activity-io-missing">{missing}</p>
            ) : (
              <IoBlock
                label={outputLabel(tool ?? toolPresentation(item))}
                text={item.output}
                copyName="output"
                onCopy={copyOutput}
                onOpenWide={wideOutput}
              />
            )}
          </div>
        ) : null
      ) : messageToggle && expanded ? (
        <div className="activity-row-body raw-logs-message-body" id={bodyId}>
          <div className="activity-io-head">
            <span className="activity-io-label">
              {item.kind === "error"
                ? "Harness 错误"
                : item.kind === "notification"
                  ? "Harness 通知"
                  : "消息"}
            </span>
            <button
              type="button"
              className="button button-sm button-ghost activity-io-copy"
              onClick={() => onCopyText(activityLabel(item), item.text ?? "")}
              title={`Copy ${activityLabel(item)}`}
            >
              <Copy size={11} strokeWidth={1.75} aria-hidden="true" />
              <span>Copy</span>
            </button>
          </div>
          <pre className="raw-logs-message-text" tabIndex={0}>
            {item.text}
          </pre>
        </div>
      ) : null}
    </li>
  );
}
