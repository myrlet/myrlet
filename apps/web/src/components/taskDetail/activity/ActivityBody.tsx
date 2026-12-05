/** Kind-specific expanded body for one Activity item. Rendering only; no Harness parsing. */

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
  lineRange,
  safeHttpUrl,
  structuredInput,
  targetSummary,
} from "../activityFacts";
import { IoBlock, MetaLine } from "./rowParts";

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
        此事件过大，Worker 未上传其内容（{bytes} 字节）。完整原始日志仍在归档中。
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
                ? "助手消息"
                : data.role === "user"
                  ? "用户消息"
                  : "系统消息"}
              {data.isSynthetic === true ? " · 合成输入" : ""}
            </span>
            <button
              type="button"
              className="button button-sm button-ghost activity-io-copy"
              onClick={() => onCopyText("Activity message", data.text)}
              title="Copy message"
            >
              Copy
            </button>
          </div>
          <pre className="raw-logs-message-text" tabIndex={0}>
            {data.text}
          </pre>
          <MetaLine parts={[activityStatusLabel(item)]} />
        </div>
      );
    }
    case "reasoning": {
      const data = dataAs<ReasoningData>(item.data);
      return (
        <div className="activity-row-body">
          <MetaLine
            parts={[
              activityStatusLabel(item),
              formatDuration(data.durationMs),
              data.estimatedTokens == null ? null : `~${data.estimatedTokens} tokens`,
            ]}
          />
          {data.displaySummary == null ? (
            <p className="activity-io-missing">
              该 Harness 未提供可展示的思考摘要；原始推理内容保留在授权原始日志中。
            </p>
          ) : (
            <p className="activity-reasoning-summary">{data.displaySummary}</p>
          )}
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
            onCopy={() => onCopyText("Command", data.command)}
          />
          <MetaLine
            parts={[
              activityStatusLabel(item),
              data.exitCode == null ? "exit unknown" : `exit ${data.exitCode}`,
              formatDuration(data.durationMs),
              data.progress,
            ]}
          />
          {output == null ? (
            <p className="activity-io-missing">
              {data.status === "running"
                ? "尚未产生输出：执行器仍在进行此调用。"
                : "执行器未记录此命令的输出。"}
            </p>
          ) : (
            <IoBlock
              label={data.stderr != null && data.stdout == null ? "stderr" : "output"}
              text={output}
              copyName="output"
              onCopy={() => onCopyText("Command output", output)}
              onOpenWide={onOpenWide === undefined ? undefined : () => onOpenWide(item.seq)}
            />
          )}
        </div>
      );
    }
    case "fileRead": {
      const data = dataAs<FileReadData>(item.data);
      return (
        <div className="activity-row-body">
          <p className="activity-tool-target">
            <span>file</span>
            <span className="mono">{data.path ?? "路径未记录"}</span>
          </p>
          <MetaLine
            parts={[
              activityStatusLabel(item),
              lineRange(data.startLine, data.lineLimit),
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
            parts={[activityStatusLabel(item), formatDuration(data.durationMs), data.progress]}
          />
          {data.files.length === 0 ? (
            <p className="activity-io-missing">此调用未报告文件路径。</p>
          ) : (
            <ul className="activity-file-list">
              {data.files.map((file, index) => {
                const counts = fileCounts(file);
                return (
                  <li key={`${file.path}:${index}`} className="activity-file-entry">
                    <span className="activity-file-action">{fileActionLabel(file)}</span>
                    <span className="mono activity-file-path" title={file.path}>
                      {targetSummary(file.path)}
                      {file.oldPath == null ? "" : ` ← ${targetSummary(file.oldPath)}`}
                    </span>
                    <span className="activity-file-counts mono tabular">
                      {counts ?? "行数未知"}
                    </span>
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
              activityStatusLabel(item),
              formatDuration(data.durationMs),
              data.progress,
            ]}
          />
          {input == null ? (
            <p className="activity-io-missing">未记录此调用的输入。</p>
          ) : (
            <IoBlock
              label="input"
              text={input}
              copyName="input"
              onCopy={() => onCopyText("Tool input", input)}
            />
          )}
          {data.output == null ? (
            <p className="activity-io-missing">
              {data.status === "running"
                ? "尚未产生输出：执行器仍在进行此调用。"
                : "执行器未记录此调用的输出。"}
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
              activityStatusLabel(item),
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
            Myrlet 尚未识别此原生事件；它的全部原始内容仍在原始日志中。
          </p>
        </div>
      );
    }
  }
}
