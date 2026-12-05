/**
 * Compact Recent Activity feed embedded directly in the Unified Task Panel.
 *
 * Reads only the latest 3–5 real Activity items from the Hub (never loading
 * hundreds of rows up front) and never fabricates descriptions beyond the
 * captured event fields. Clicking any item expands inline Execution Details
 * focused on that exact `seq`.
 */

import { useEffect, useRef, useState } from "react";
import { AlertCircle, Bell, MessageSquare, Terminal } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { ActivityItem } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import {
  activityLabel,
  compactCommandPreview,
  firstLine,
  reportedError,
  toolInputSummary,
  toolPresentation,
  targetSummary,
} from "./activityFacts";

const MAX_RECENT = 5;

function formatSeq(seq: number): string {
  return `#${String(seq).padStart(3, "0")}`;
}

function summarizeItem(item: ActivityItem): { primary: string; detail: string | null } {
  const label = activityLabel(item);
  if (item.kind === "toolCall") {
    const tool = toolPresentation(item);
    const preview =
      tool.description ??
      (tool.kind === "bash" ? compactCommandPreview(tool.command) : null) ??
      (tool.kind !== "unknown" && tool.target !== null ? targetSummary(tool.target) : null) ??
      toolInputSummary(item);
    return {
      primary: label,
      detail: preview !== null && preview !== label ? preview : null,
    };
  }
  return {
    primary: label,
    detail: firstLine(item.text),
  };
}

export interface RecentActivityFeedProps {
  readonly client: HubClient | null;
  readonly taskId: string;
  readonly activityCount: number;
  readonly hint?: ActivityHint | null;
  readonly live: boolean;
  readonly workerOffline: boolean;
  readonly onInspectSeq: (seq: number) => void;
}

export function RecentActivityFeed({
  client,
  taskId,
  activityCount,
  hint = null,
  live,
  workerOffline,
  onInspectSeq,
}: RecentActivityFeedProps) {
  const [items, setItems] = useState<readonly ActivityItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const reqRef = useRef(0);
  const hintRevision = hint?.taskId === null || hint?.taskId === taskId ? hint?.revision ?? 0 : 0;

  useEffect(() => {
    setItems([]);
    setFailed(false);
    setLoading(false);
  }, [taskId]);

  useEffect(() => {
    if (client === null || activityCount <= 0) {
      setItems([]);
      setLoading(false);
      return;
    }
    const token = ++reqRef.current;
    let cancelled = false;
    setLoading(true);
    // Fetch only the tail window (last 8 items) so we never pull large histories eagerly.
    const after = activityCount > 8 ? activityCount - 9 : null;
    void client.getTaskActivity(taskId, after, 12).then(
      (res) => {
        if (cancelled || token !== reqRef.current) return;
        setItems(res.items.slice(-MAX_RECENT));
        setFailed(false);
        setLoading(false);
      },
      () => {
        if (cancelled || token !== reqRef.current) return;
        setFailed(true);
        setLoading(false);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [activityCount, client, hintRevision, taskId]);

  return (
    <section className="recent-activity-section" aria-label="最近活动">
      <div className="task-section-head">
        <h3 className="recent-activity-heading">
          最近活动
          {live && items.length > 0 ? (
            <span className="recent-live-dot" title="实时采集中的事件流" aria-hidden="true" />
          ) : null}
        </h3>
      </div>

      {failed ? (
        <p className="task-section-empty">暂时无法读取最近事件，可展开下方执行明细重试。</p>
      ) : activityCount === 0 ? (
        <p className="task-section-empty">
          {live
            ? "执行中，尚未采集到结构化事件。"
            : workerOffline
              ? "Worker 当前离线，无最近事件记录。"
              : "尚未采集到执行事件。"}
        </p>
      ) : items.length === 0 && loading ? (
        <p className="task-section-empty" role="status">正在读取最近活动…</p>
      ) : (
        <ul className="recent-activity-list" aria-label="Latest observed events">
          {items.map((item) => {
            const { primary, detail } = summarizeItem(item);
            const isErr = reportedError(item);
            const isRunningTool = live && item.kind === "toolCall" && item.status === "running";
            return (
              <li
                key={item.seq}
                className="recent-activity-row"
                data-kind={item.kind}
                data-error={isErr || undefined}
                data-running={isRunningTool || undefined}
              >
                <button
                  type="button"
                  className="recent-activity-btn"
                  onClick={() => onInspectSeq(item.seq)}
                  title={`展开执行明细查看 ${formatSeq(item.seq)}`}
                >
                  <span className="recent-activity-icon" aria-hidden="true">
                    {isErr ? (
                      <AlertCircle size={12} strokeWidth={2} />
                    ) : item.kind === "notification" ? (
                      <Bell size={12} strokeWidth={1.75} />
                    ) : item.kind === "toolCall" ? (
                      <Terminal size={12} strokeWidth={1.75} />
                    ) : (
                      <MessageSquare size={12} strokeWidth={1.75} />
                    )}
                  </span>
                  <span className="recent-activity-seq mono tabular">{formatSeq(item.seq)}</span>
                  <span className="recent-activity-kind">{primary}</span>
                  {detail ? (
                    <span className="recent-activity-preview">{detail}</span>
                  ) : null}
                  {item.kind === "error" ? (
                    <span className="recent-activity-badge" data-tone="error">Harness 错误</span>
                  ) : isErr ? (
                    <span className="recent-activity-badge" data-tone="error">工具错误</span>
                  ) : item.kind === "notification" ? (
                    <span className="recent-activity-badge" data-tone="info">通知</span>
                  ) : isRunningTool ? (
                    <span className="recent-activity-badge" data-tone="running">运行中</span>
                  ) : null}
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
