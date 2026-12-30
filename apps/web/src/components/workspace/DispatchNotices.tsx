import { useState } from "react";
import { CircleAlert, X } from "lucide-react";
import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { useTaskClock } from "../../state/TaskClockContext";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { resourceLevels, silence } from "../../model/dispatch";
import { workerLabel } from "../../model/workerPresence";
import { tokenCount } from "../../model/triage";
import { formatCompactDateTime } from "../../format";
import { formatTokens } from "../taskDetail/TokenUsage";

function CatchUp() {
  const { tasks, reviews, inspect, observations, visit, partialHistory } = useDispatchFacts();
  const { factsById } = useTaskCardFacts();
  const [dismissed, dismiss] = useState<number>();
  const [expanded, expand] = useState<number>();
  if (!visit || dismissed === visit.until) return null;
  const { since, until } = visit;
  const open = expanded === until;
  const during = (at?: number | null): at is number => at != null && at > since && at <= until;
  const events: { at: number; label: string; id?: string; tone: "failed" | "merged" | "done" }[] = [];
  let finished = 0, merged = 0, failed = 0, tokens = 0;
  for (const task of tasks) {
    if (during(task.finishedAtMs)) {
      finished++;
      const failure = factsById.get(task.id)?.failed;
      if (failure) failed++;
      events.push({ at: task.finishedAtMs, label: `${failure ? "Failed run" : "Finished"} · ${task.title}`, id: task.id, tone: failure ? "failed" : "done" });
      if (during(task.createdAtMs)) { tokens += tokenCount(task.rounds.usage) ?? 0; continue; }
    } else if (during(task.createdAtMs)) events.push({ at: task.createdAtMs, label: `Created · ${task.title}`, id: task.id, tone: "done" });
    for (const r of observations.get(task.id)?.rounds ?? []) {
      if (!during(r.endedAtMs)) continue;
      if (during(r.startedAtMs)) tokens += tokenCount(r.usage) ?? 0;
      if (!during(task.finishedAtMs)) events.push({ at: r.endedAtMs, label: `Round ${r.number} ended · ${task.title}`, id: task.id, tone: "done" });
    }
  }
  for (const [key, review] of reviews) if (during(review.mergedAtMs)) {
    merged++;
    events.push({ at: review.mergedAtMs, label: `Reported merged · ${key.replace("/pull/", "#")}`, tone: "merged" });
  }
  if (!events.length) return null;
  const away = until - since;
  const elapsed = away >= 3600000 ? `${Math.floor(away / 3600000)}h` : `${Math.round(away / 60000)}m`;
  const priority = (t: "failed" | "merged" | "done") => (t === "failed" ? 0 : t === "merged" ? 1 : 2);
  return <section className="digest">
    <div className="signal-strip">
      <span id="digest-label" className="digest-label">While you were away ({elapsed}) · {finished ? `${finished} finished` : `${events.length} milestones`}
          {merged ? ` · ${merged} reported merged` : ""}{failed ? ` · ${failed} failed runs` : ""}{tokens ? ` · ${formatTokens(tokens)} tok` : ""}
          {partialHistory && " · Partial history"}
        </span>
      <button type="button" className="digest-toggle" aria-labelledby="digest-label digest-action" aria-expanded={open} onClick={() => expand(open ? undefined : until)}>
        <span id="digest-action">{open ? "Hide digest" : "View digest"}</span>
      </button>
      <button type="button" onClick={() => dismiss(until)} aria-label="Dismiss digest"><X size={14} aria-hidden="true" />Dismiss</button>
    </div>
    {open && <div className="digest-body"><p>Loaded Tasks and Space messages · Tokens from complete Tasks or Rounds within the interval</p>
      {events.sort((a, b) => priority(a.tone) - priority(b.tone) || b.at - a.at).map((event, i) => (
        <button type="button" key={i} className="digest-event-row" data-tone={event.tone} disabled={!event.id} onClick={() => event.id && inspect?.(event.id)}>
          <i className="digest-event-dot" aria-hidden="true" />
          <span className="digest-event-label">{event.label}</span>
          <time dateTime={new Date(event.at).toISOString()}>{formatCompactDateTime(event.at)}</time>
          {event.id && <span className="digest-event-action">{event.tone === "failed" ? "Inspect" : "Open"}</span>}
        </button>
      ))}
    </div>}
  </section>;
}

export function DispatchNotices({ connected, showAttention = true }: { connected: boolean; showAttention?: boolean }) {
  const [showAllIssues, setShowAllIssues] = useState(false);
  const { noticeTasks: tasks, estimates, observations, inspect, messages } = useDispatchFacts();
  const { workers, factsById } = useTaskCardFacts();
  const nowMs = useTaskClock();
  const { openWorkersWorkbench, openOverlay } = useWorkspaceStore.getState();
  const issues: { text: string; action: () => void }[] = [];
  const blocked = [...messages].reverse().find(m => /^\s*(?:@[\w:-]+[\s,]*)*\[blocked\]/i.test(m.markdown) && m.taskId &&
    tasks.some(t => t.id === m.taskId && t.status !== "finished" && t.status !== "cancelled") &&
    !messages.some(n => n.taskId === m.taskId && n.createdAtMs > m.createdAtMs && /^\s*(?:@[\w:-]+[\s,]*)*\[(unblocked|resolved|approved|merged)\]/i.test(n.markdown)));
  if (blocked) issues.push({ text: "[blocked] in Chat", action: () => openOverlay("chat") });
  for (const t of tasks) {
    if (t.archivedAtMs) continue;
    const fact = factsById.get(t.id);
    const failed = fact?.failed && fact.updatedAtMs >= t.updatedAtMs && t.status === "finished";
    const stalled = connected && t.workerOnline && t.status === "running" && silence(observations.get(t.id), nowMs)?.tone === "stalled?";
    const impact = estimates.get(t.id)?.impact;
    if (failed || stalled) issues.push({ text: `${t.handle ? `@${t.handle}` : `#${t.id.slice(-6)}`} ${failed ? "failed run" : "stalled?"}${impact ? ` · blocking ${impact}` : ""}`, action: () => inspect?.(t.id) });
  }
  for (const worker of workers) {
    if (!connected || !worker.online || worker.revoked || worker.approval !== "approved") continue;
    const { low, disk } = resourceLevels(worker);
    if (low) issues.push({ text: `${workerLabel(worker)} ${Math.round(disk!)}% disk free`, action: () => openWorkersWorkbench(worker.workerId) });
  }
  const MAX_VISIBLE = 3;
  const visibleIssues = showAllIssues ? issues : issues.slice(0, MAX_VISIBLE);
  const hiddenCount = issues.length - visibleIssues.length;
  return <><CatchUp />{showAttention && issues.length > 0 && <nav className="signal-strip attention" aria-label="Needs attention">
    <CircleAlert size={13} />
    {visibleIssues.map(({ text, action }, i) => <button key={i} onClick={action}>{text}</button>)}
    {hiddenCount > 0 && (
      <button type="button" className="attention-more" onClick={() => setShowAllIssues(true)}>
        +{hiddenCount} more
      </button>
    )}
    {showAllIssues && issues.length > MAX_VISIBLE && (
      <button type="button" className="attention-more" onClick={() => setShowAllIssues(false)}>
        Show less
      </button>
    )}
  </nav>}</>;
}
