/** Kind-specific expanded body for one Activity item. Rendering only; no Harness parsing. */

import { Copy } from "lucide-react";
import { MarkdownText } from "../MarkdownText";
import type {
  ActivityItem,
  BackgroundTaskData,
  CommandData,
  ErrorData,
  FileChangeData,
  FileReadData,
  LifecycleData,
  MessageData,
  NotificationData,
  ReasoningData,
  ToolCallData,
  UnknownData,
} from "../../../api/types";
import { isOmitted } from "../../../api/types";
import {
  activityStatusLabel,
  commandOutput,
  fileActionLabel,
  fileCounts,
  formatDuration,
  itemStatus,
  lineRange,
  reasoningMeta,
  reasoningSummary,
  reasoningText,
  safeHttpUrl,
  structuredInput,
} from "../activityFacts";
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

/** Omitted payloads retain their `kind`; the present payload is the matching typed shape. */
function dataAs<T>(data: unknown): T {
  return data as T;
}

function OmittedBody({ bytes }: { readonly bytes: number }) {
  return (
    <div className="activity-row-body">
      <p className="activity-io-missing">
        This event is too large, so the Worker did not upload its content ({bytes} bytes). The full raw log remains in the archive.
      </p>
    </div>
  );
}

/** The expanded body, or `null` for kinds that have nothing more to show. */
export function ActivityBody({ item, onCopyText, onOpenWide }: ActivityBodyProps) {
  if (isOmitted(item.data)) {
    return <OmittedBody bytes={item.data.omittedBytes} />;
  }
  switch (item.kind) {
    case "lifecycle": {
      const data = dataAs<LifecycleData>(item.data);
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
      const data = dataAs<MessageData>(item.data);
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
      const data = dataAs<ReasoningData>(item.data);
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
    case "command": {
      const data = dataAs<CommandData>(item.data);
      const output = commandOutput(data);
      return (
        <div className="activity-row-body">
          <IoBlock
            label="command"
            text={data.command}
            copyName="command"
            tone="command"
            onCopy={() => onCopyText("Command", data.command)}
          />
          <div className="activity-meta-badges mono tabular">
            {data.exitCode != null ? (
              <span
                className="activity-exit-badge"
                data-ok={data.exitCode === 0 ? "true" : "false"}
              >
                exit {data.exitCode}
              </span>
            ) : null}
            {activeStatusLabel(item) ? <span>{activeStatusLabel(item)}</span> : null}
            {formatDuration(data.durationMs) ? <span>{formatDuration(data.durationMs)}</span> : null}
            {data.progress ? <span>{data.progress}</span> : null}
          </div>
          {output == null ? (
            <p className="activity-io-missing">
              {data.status === "running"
                ? "No output yet: the executor is still running this call."
                : "The executor did not record output for this command."}
            </p>
          ) : (
            <IoBlock
              label={data.stderr != null && data.stdout == null ? "stderr" : "output"}
              text={output}
              copyName="output"
              tone="output"
              onCopy={() => onCopyText("Command output", output)}
              onOpenWide={onOpenWide === undefined ? undefined : () => onOpenWide(item.seq)}
            />
          )}
        </div>
      );
    }
    case "fileRead": {
      const data = dataAs<FileReadData>(item.data);
      const range = lineRange(data.startLine, data.lineLimit);
      return (
        <div className="activity-row-body">
          <div className="activity-file-entry">
            <span className="activity-file-action" data-action="read">
              Read
            </span>
            <span className="mono activity-file-path" title={data.path ?? undefined}>
              {data.path ?? "Path not recorded"}
            </span>
            {range ? <span className="activity-line-range mono tabular">{range}</span> : null}
          </div>
          <MetaLine
            parts={[
              activeStatusLabel(item),
              formatDuration(data.durationMs),
              data.progress,
            ]}
          />
        </div>
      );
    }
    case "fileChange": {
      const data = dataAs<FileChangeData>(item.data);
      return (
        <div className="activity-row-body">
          <MetaLine
            parts={[activeStatusLabel(item), formatDuration(data.durationMs), data.progress]}
          />
          {data.files.length === 0 ? (
            <p className="activity-io-missing">This call did not report any file paths.</p>
          ) : (
            <ul className="activity-file-list">
              {data.files.map((file, index) => {
                const added = file.addedLines ?? null;
                const removed = file.deletedLines ?? null;
                const hasCounts = added !== null || removed !== null;
                const total = (added ?? 0) + (removed ?? 0);
                const addBlocks = total > 0 ? Math.round(((added ?? 0) / total) * 5) : 0;
                const delBlocks = total > 0 ? 5 - addBlocks : 0;
                const fallbackCounts = fileCounts(file);
                return (
                  <li key={`${file.path}:${index}`} className="activity-file-entry">
                    <span className="activity-file-action" data-action={file.action ?? "edit"}>
                      {fileActionLabel(file)}
                    </span>
                    <span className="mono activity-file-path" title={file.path}>
                      {file.path}
                      {file.oldPath == null ? "" : ` ← ${file.oldPath}`}
                    </span>
                    {hasCounts ? (
                      <span
                        className="activity-file-counts mono tabular"
                        title={fallbackCounts ?? undefined}
                      >
                        {added !== null && added > 0 ? (
                          <span className="activity-diff-add">+{added}</span>
                        ) : null}
                        {removed !== null && removed > 0 ? (
                          <span className="activity-diff-del">-{removed}</span>
                        ) : null}
                        {total === 0 ? <span className="activity-diff-zero">0</span> : null}
                        {total > 0 ? (
                          <span className="activity-diff-blocks" aria-hidden="true">
                            {Array.from({ length: addBlocks }, (_u, i) => (
                              <span key={`a${i}`} className="activity-diff-block" data-kind="add" />
                            ))}
                            {Array.from({ length: delBlocks }, (_u, i) => (
                              <span key={`d${i}`} className="activity-diff-block" data-kind="del" />
                            ))}
                          </span>
                        ) : null}
                      </span>
                    ) : (
                      <span className="activity-file-counts mono tabular">
                        {fallbackCounts ?? "—"}
                      </span>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      );
    }
    case "toolCall": {
      const data = dataAs<ToolCallData>(item.data);
      const input = structuredInput(data.input);
      return (
        <div className="activity-row-body">
          <MetaLine
            parts={[
              data.name,
              activeStatusLabel(item),
              formatDuration(data.durationMs),
              data.progress,
            ]}
          />
          {input == null ? (
            <p className="activity-io-missing">No input recorded for this call.</p>
          ) : (
            <IoBlock
              label="input"
              text={input}
              copyName="input"
              tone="input"
              onCopy={() => onCopyText("Tool input", input)}
            />
          )}
          {data.output == null ? (
            <p className="activity-io-missing">
              {data.status === "running"
                ? "No output yet: the executor is still running this call."
                : "The executor did not record output for this call."}
            </p>
          ) : (
            <IoBlock
              label="output"
              text={data.output}
              copyName="output"
              onCopy={() => onCopyText("Tool output", data.output ?? "")}
            />
          )}
        </div>
      );
    }
    case "backgroundTask": {
      const data = dataAs<BackgroundTaskData>(item.data);
      return (
        <div className="activity-row-body">
          <MetaLine
            parts={[
              `task ${data.taskId}`,
              activeStatusLabel(item),
              data.reportedStatus,
              formatDuration(data.durationMs),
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
      const data = dataAs<NotificationData>(item.data);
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
      const data = dataAs<ErrorData>(item.data);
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
    case "unknown": {
      const data = dataAs<UnknownData>(item.data);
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
