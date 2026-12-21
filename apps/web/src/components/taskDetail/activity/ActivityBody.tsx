/** Kind-specific expanded body for one Activity item. Rendering only; no Harness parsing. */

import { Copy } from "lucide-react";
import { MarkdownText } from "../MarkdownText";
import type { ActivityItem } from "../../../api/types";
import {
  activityStatusLabel,
  itemStatus,
  reasoningMeta,
  reasoningSummary,
  reasoningText,
  structuredInput,
  toolCategory,
} from "../activityFacts";
import { formatDurationMs } from "../../../format";
import { safeHttpUrl } from "../../../model/triage";
import { IoBlock, MetaLine } from "./rowParts";

function activeStatusLabel(item: ActivityItem): string | null {
  const status = itemStatus(item);
  if (status === "completed") return null;
  return activityStatusLabel(item);
}

export interface ActivityBodyProps {
  readonly item: ActivityItem;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onOpenWide?: (seq: number) => void;
}

/** The expanded body, or `null` for kinds that have nothing more to show. */
export function ActivityBody({ item, onCopyText, onOpenWide }: ActivityBodyProps) {
  switch (item.kind) {
    case "omitted":
      return (
        <div className="activity-row-body">
          <p className="activity-io-missing">
            This event is too large, so the Worker did not upload its content ({item.data.omittedBytes} bytes). The full raw log remains in the archive.
          </p>
        </div>
      );
    case "lifecycle": {
      const data = item.data;
      return (
        <div className="activity-row-body">
          <MetaLine
            parts={[
              `${data.scope} / ${data.phase}`,
              data.stopReason == null ? null : `stop: ${data.stopReason}`,
              data.willRetry === true ? "will retry" : null,
              data.aborted === true ? "aborted" : null,
            ]}
          />
        </div>
      );
    }
    case "message": {
      const data = item.data;
      return (
        <div className="activity-row-body raw-logs-message-body">
          <div className="activity-io-head">
            <span className="activity-io-label">
              {data.role === "assistant"
                ? "Assistant message"
                : data.role === "user"
                  ? "User message"
                  : "System message"}
              {data.isSynthetic === true ? " · Synthetic input" : ""}
            </span>
            <button
              type="button"
              className="button button-sm button-ghost activity-io-copy"
              onClick={() => onCopyText("Activity message", data.text)}
              title="Copy message"
            >
              <Copy size={11} strokeWidth={1.75} aria-hidden />
              <span>Copy</span>
            </button>
          </div>
          {data.role === "assistant" ? (
            <MarkdownText markdown={data.text} />
          ) : (
            <pre className="raw-logs-message-text" tabIndex={0}>{data.text}</pre>
          )}
          <MetaLine parts={[activeStatusLabel(item)]} />
        </div>
      );
    }
    case "reasoning": {
      const data = item.data;
      const summary = reasoningSummary(data);
      const text = reasoningText(data);
      return (
        <div className="activity-row-body">
          <MetaLine parts={[activeStatusLabel(item), ...reasoningMeta(data)]} />
          {summary !== null ? (
            <div className="activity-reasoning-block">
              <span className="activity-io-label">Provider display summary</span>
              <p className="activity-reasoning-summary">{summary}</p>
            </div>
          ) : null}
          {text !== null ? (
            <div className="activity-reasoning-block">
              <span className="activity-io-label">Emitted thinking</span>
              <pre className="activity-reasoning-text" tabIndex={0}>
                {text}
              </pre>
            </div>
          ) : null}
          {summary === null && text === null ? (
            <p className="activity-io-missing">
              No reasoning text or provider display summary was supplied for this reasoning
              block. Any raw Harness output remains in the raw log archive.
            </p>
          ) : null}
        </div>
      );
    }
    case "toolCall": {
      const data = item.data;
      const output = data.output;
      const fields = data.input && typeof data.input === "object" ? data.input as Record<string, unknown> : null;
      const shell = toolCategory(data) === "shell" || (data.category == null && data.name === "commandExecution");
      const command = shell ? fields?.command ?? fields?.cmd : null;
      const input = structuredInput(data.input);
      const inputBlock = typeof command === "string" ? (
        <>
          <IoBlock label="Command" text={command} copyName="command" tone="input" previewLines={8}
            onCopy={() => onCopyText("Command", command)} />
          {input && fields && Object.keys(fields).length > 1 && (
            <details className="activity-full-input">
              <summary>Full input JSON</summary>
              <IoBlock label="Input" text={input} copyName="input" tone="input" onCopy={() => onCopyText("Tool input", input)} />
            </details>
          )}
        </>
      ) : input == null ? (
        <p className="activity-io-missing">No input recorded for this call.</p>
      ) : (
        <IoBlock label="Input" text={input} copyName="input" tone="input" onCopy={() => onCopyText("Tool input", input)} />
      );
      const outputBlock = output == null ? (
        <p className="activity-io-missing">
          {data.status === "running" ? "No output yet: the executor is still running this call."
            : "The executor did not record output for this call."}
        </p>
      ) : (
        <IoBlock label={data.truncated ? "Output · truncated" : "Output"} text={output} copyName="output"
          previewLines={data.isError ? 8 : undefined}
          onCopy={() => onCopyText("Tool output", output)}
          onOpenWide={onOpenWide === undefined ? undefined : () => onOpenWide(item.seq)} />
      );
      return (
        <div className="activity-row-body">
          <MetaLine parts={[data.name, activeStatusLabel(item), formatDurationMs(data.durationMs), data.progress]} />
          {data.isError && output != null ? <>{outputBlock}{inputBlock}</> : <>{inputBlock}{outputBlock}</>}
        </div>
      );
    }
    case "backgroundTask": {
      const data = item.data;
      return (
        <div className="activity-row-body">
          <MetaLine
            parts={[
              `task ${data.taskId}`,
              activeStatusLabel(item),
              data.reportedStatus,
              formatDurationMs(data.durationMs),
            ]}
          />
          {data.description == null ? null : (
            <p className="activity-meta-text">{data.description}</p>
          )}
          {data.summary == null ? null : (
            <p className="activity-meta-text">{data.summary}</p>
          )}
        </div>
      );
    }
    case "notification": {
      const data = item.data;
      const url = safeHttpUrl(data.url);
      return (
        <div className="activity-row-body">
          <MetaLine parts={[data.action, data.provider, data.identifier]} />
          <p className="activity-meta-text">{data.text}</p>
          {url === null ? null : (
            <a
              className="activity-safe-link"
              href={url}
              target="_blank"
              rel="noreferrer noopener"
            >
              {url}
            </a>
          )}
        </div>
      );
    }
    case "error": {
      const data = item.data;
      return (
        <div className="activity-row-body">
          <MetaLine parts={[data.code == null ? null : `code ${data.code}`]} />
          <pre className="activity-message-full" tabIndex={0}>
            {data.text}
          </pre>
          <button
            type="button"
            className="button button-sm button-ghost activity-io-copy"
            onClick={() => onCopyText("Harness error", data.text)}
          >
            Copy
          </button>
        </div>
      );
    }
    case "output": {
      const data = item.data;
      return (
        <div className="activity-row-body">
          <div className="activity-io-head">
            <span className="activity-io-label">Final output</span>
            <button
              type="button"
              className="button button-sm button-ghost activity-io-copy"
              onClick={() => onCopyText("Activity output", data.text)}
              title="Copy output"
            >
              <Copy size={11} strokeWidth={1.75} aria-hidden />
              <span>Copy</span>
            </button>
          </div>
          <pre className="raw-logs-message-text" tabIndex={0}>{data.text}</pre>
        </div>
      );
    }
    case "unknown": {
      const data = item.data;
      return (
        <div className="activity-row-body">
          <MetaLine
            parts={[
              item.sourceType == null ? null : `type: ${item.sourceType}`,
              item.sourceSubtype == null ? null : `subtype: ${item.sourceSubtype}`,
              `count: ${data.count}`,
            ]}
          />
          <p className="activity-io-missing">
            Myrlet does not recognize this native event yet; its full raw content remains in the raw log.
          </p>
        </div>
      );
    }
  }
}
