import { useEffect, useRef, useState, type RefObject } from "react";
import { ChevronRight } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { ActivityItem } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { useLatestActivity } from "../../state/useLatestActivity";
import { firstLine, toolDisplayName, toolInputSummary } from "./activityFacts";
import "./activity-signal.css";

// A pulse acknowledges one actual Hub event, including while Raw Logs is closed.
const SIGNAL_MS = 3200;

/** Exactly the fields this line displays; a re-read that corrects them is a new record. */
function displayedFingerprint(item: ActivityItem): string {
  return [
    item.seq,
    item.kind,
    item.name ?? "",
    item.text ?? "",
    item.input ?? "",
    item.status ?? "",
    item.isError === true ? "error" : "",
  ].join("\u0000");
}

export function ActivitySignal({ client, taskId, count, hint, onOpen, triggerRef }: {
  client: HubClient | null;
  taskId: string;
  count: number;
  hint?: ActivityHint;
  onOpen: () => void;
  triggerRef?: RefObject<HTMLButtonElement | null>;
}) {
  const latest = useLatestActivity(client, taskId, count, hint?.revision);
  const hintAt = hint?.createdAtMs;
  const fingerprint = latest === null ? null : displayedFingerprint(latest);
  const seenRef = useRef<string | null>(null);
  const [pulse, setPulse] = useState<{ key: string; expiresAt: number } | null>(null);

  // Only a record that actually changed since this line started showing, carrying
  // a matching recent Hub hint, may pulse. The first observation is a mount, an
  // unchanged refresh keeps the same fingerprint, and a failed read leaves the
  // previous item in place, so none of those animate.
  useEffect(() => {
    const previous = seenRef.current;
    seenRef.current = fingerprint;
    if (fingerprint === null || previous === null || fingerprint === previous) return;
    if (hintAt === undefined) return;
    const age = Date.now() - hintAt;
    if (age < 0 || age >= SIGNAL_MS) return;
    if (latest?.kind === "toolCall" && latest.status !== "running") return;
    setPulse({ key: fingerprint, expiresAt: hintAt + SIGNAL_MS });
  }, [fingerprint, hintAt, latest]);

  useEffect(() => {
    if (pulse === null) return;
    const remaining = pulse.expiresAt - Date.now();
    if (remaining <= 0) {
      setPulse(null);
      return;
    }
    const timer = window.setTimeout(() => setPulse(null), remaining);
    return () => window.clearTimeout(timer);
  }, [pulse]);

  const tool = latest?.kind === "toolCall" ? toolDisplayName(latest) : null;
  const summary = latest === null
    ? null
    : latest.kind === "toolCall" ? toolInputSummary(latest) : firstLine(latest.text);
  const title = summary ?? tool;
  const label = tool !== null && summary !== null ? `${tool}: ${summary}` : title;
  const fresh = pulse !== null && pulse.key === fingerprint && pulse.expiresAt > Date.now();
  return <button ref={triggerRef} type="button" className="activity-signal"
    data-fresh={fresh || undefined} onClick={onOpen}
    title={label ? `${label} · 查看执行日志` : "查看执行日志"}>
    <span className="activity-signal-mark" aria-hidden="true"><i/><i/><i/></span>
    {title && <span className="activity-signal-label">最近活动</span>}
    <span className="activity-signal-text">{title ?? "查看执行日志"}</span>
    {tool !== null && summary !== null && <span className="activity-signal-tool">{tool}</span>}
    <ChevronRight size={12} aria-hidden="true"/>
    {title && <span className="visually-hidden">查看执行日志</span>}
  </button>;
}
