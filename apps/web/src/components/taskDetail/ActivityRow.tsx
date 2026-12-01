/**
 * Activity timeline rows: one compact row per captured item, a tool icon for a
 * call's kind, a red left border for a reported error, and an accordion that
 * reveals the complete stored input and output with Copy actions.
 *
 * Expansion is keyed by `seq`, so a re-read that corrects the same item keeps
 * the row open and the reader's focus where they left it.
 */

import { useCallback, useEffect, useState } from "react";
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
  toolPresentation,
  targetSummary,
} from "./activityFacts";

/* --------------------------------------------------------------------- */
/* Timeline rows                                                          */
/* --------------------------------------------------------------------- */

interface IoBlockProps {
  readonly label: string;
  readonly text: string;
  readonly onCopy: () => void;
  readonly onOpenWide?: () => void;
}

/** One complete stored value, wrapped for narrow panes and scrollable when tall. */
function IoBlock({ label, text, onCopy, onOpenWide }: IoBlockProps) {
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
  const text = preview(item.text);
  const statusLabel = toolStatusLabel(item);
  const isTool = item.kind === "toolCall";
  const tool = isTool ? toolPresentation(item) : null;
  const bodyId = `activity-item-${item.seq}`;
  const summary = isTool
    ? tool?.description ??
      (tool?.target === null || tool?.target === undefined
        ? firstLine(item.input)
        : targetSummary(tool.target))
    : null;
  const missing = missingOutputNote(item);
  const [messageOpen, setMessageOpen] = useState(false);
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
      data-seq={item.seq}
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
            <span className="activity-kind">{tool?.label ?? activityLabel(item)}</span>
            {summary === null ? null : (
              <span
                className="activity-row-preview"
                title={tool?.target ?? summary}
                aria-hidden="true"
              >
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
        {reportedError(item) ? (
          <span
            className="activity-status"
            data-status="error"
            title="The Harness reported this tool call as an error; Activity is not a Task verdict."
          >
            工具报告错误
          </span>
        ) : null}
      </div>

      {reportedError(item) && !expanded ? (
        <p className="activity-error-preview">
          <span className="activity-error-output">{firstLine(item.output) ?? "未记录输出"}</span>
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
            {tool?.kind === "bash" ? (
              <>
                <IoBlock
                  label="command"
                  text={tool.command ?? item.input ?? ""}
                  onCopy={copyInput}
                />
                {item.output == null ? (
                  missing === null ? null : <p className="activity-io-missing">{missing}</p>
                ) : (
                  <IoBlock label="output" text={item.output} onCopy={copyOutput} />
                )}
              </>
            ) : tool?.kind === "read" ? (
              <>
                <p className="activity-tool-target">
                  <span>file</span>
                  <span className="mono">{tool.target ?? "路径未记录"}</span>
                </p>
                {item.output == null ? (
                  missing === null ? null : <p className="activity-io-missing">{missing}</p>
                ) : (
                  <IoBlock
                    label="content"
                    text={item.output}
                    onCopy={copyOutput}
                    onOpenWide={
                      onOpenWide === undefined || item.output.length < 1200
                        ? undefined
                        : () => onOpenWide(item.seq)
                    }
                  />
                )}
              </>
            ) : tool?.kind === "edit" || tool?.kind === "write" ? (
              <>
                <p className="activity-tool-target">
                  <span>{tool.kind === "edit" ? "编辑目标" : "写入目标"}</span>
                  <span className="mono">{tool.target ?? "路径未记录"}</span>
                </p>
                {item.output == null ? (
                  missing === null ? null : <p className="activity-io-missing">{missing}</p>
                ) : (
                  <IoBlock label="已记录结果" text={item.output} onCopy={copyOutput} />
                )}
                {item.input == null ? null : (
                  <details className="activity-raw-details">
                    <summary>查看原始输入</summary>
                    <pre className="activity-io-value">{item.input}</pre>
                  </details>
                )}
              </>
            ) : (
              <>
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
              </>
            )}
          </div>
        ) : null
      ) : (
        <>
          <p className="activity-text" data-expanded={messageOpen ? "true" : undefined}>
            {messageOpen ? item.text : text}
          </p>
          {item.text != null && item.text.length > 400 ? (
            <button
              type="button"
              className="activity-message-more"
              onClick={() => setMessageOpen((current) => !current)}
            >
              {messageOpen ? "收起消息" : "展开完整消息"}
            </button>
          ) : null}
        </>
      )}
    </li>
  );
}

export type ActivityTimelineEntry =
  | { readonly type: "single"; readonly item: ActivityItem }
  | {
      readonly type: "group";
      readonly items: readonly ActivityItem[];
      readonly label: string;
      readonly target: string | null;
      readonly kind: "read" | "edit" | "write";
    };

function basename(path: string | null): string {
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

export function ActivityToolGroup({
  items,
  label,
  target,
  kind,
  onCopyText,
  focusSeq,
  onOpenWide,
}: {
  readonly items: readonly ActivityItem[];
  readonly label: string;
  readonly target: string | null;
  readonly kind: "read" | "edit" | "write";
  readonly onCopyText: (label: string, text: string) => void;
  readonly focusSeq?: number | null;
  readonly onOpenWide?: (seq: number) => void;
}) {
  const [open, setOpen] = useState(false);
  const [expandedRows, setExpandedRows] = useState<ReadonlySet<number>>(() => new Set());
  useEffect(() => {
    if (focusSeq !== null && focusSeq !== undefined && items.some((item) => item.seq === focusSeq)) {
      setOpen(true);
      setExpandedRows((current) => {
        if (current.has(focusSeq)) return current;
        const next = new Set(current);
        next.add(focusSeq);
        return next;
      });
    }
  }, [focusSeq, items]);
  const toggleRow = (seq: number): void => {
    setExpandedRows((current) => {
      const next = new Set(current);
      if (next.has(seq)) next.delete(seq);
      else next.add(seq);
      return next;
    });
  };
  const first = items[0].seq;
  const last = items[items.length - 1].seq;
  const Icon = toolIcon(label);
  const fileNames = Array.from(
    new Set(
      items
        .map((item) => toolPresentation(item).target)
        .filter((path): path is string => path !== null)
        .map((path) => {
          const slash = path.lastIndexOf("/");
          return slash >= 0 ? path.slice(slash + 1) : path;
        }),
    ),
  );
  const groupTarget =
    kind === "read"
      ? `${fileNames.slice(0, 2).join(", ")}${
          fileNames.length > 2 ? ` +${fileNames.length - 2}` : ""
        }`
      : fileNames[0] ?? basename(target);
  return (
    <details
      className="activity-tool-group"
      data-tool={kind}
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>
        <span className="activity-seq mono tabular">
          {first}–{last}
        </span>
        <Icon size={13} strokeWidth={1.75} aria-hidden="true" />
        <span className="activity-kind">{label}</span>
        <span className="activity-group-target mono">{groupTarget}</span>
        <span className="activity-group-count">
          {items.length} 次{kind === "read" ? "读取" : "修改"}
        </span>
      </summary>
      <ul className="activity-group-list">
        {items.map((item) => (
          <ActivityRow
            key={item.seq}
            item={item}
            expanded={expandedRows.has(item.seq)}
            onToggle={toggleRow}
            onCopyText={onCopyText}
            onOpenWide={onOpenWide}
          />
        ))}
      </ul>
    </details>
  );
}
