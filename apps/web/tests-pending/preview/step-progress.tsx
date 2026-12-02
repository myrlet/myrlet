// This entry is loaded only by step-preview.html on the Vite dev server.
import { useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { ArrowLeft, ArrowRight, Check, Circle, CircleDot, RotateCcw } from "lucide-react";

import { taskRecord, taskSummary, workerRecord } from "../__tests__/support/fixtures";
import { TaskStatusBadge } from "../../src/components/StatusBadge";
import { HarnessGlyph, harnessName } from "../../src/components/workers/WorkerInventory";
import type { ExecutorKind } from "../../src/api/types";
import { BrandMark } from "../../src/components/BrandMark";
import { TaskDetailPanel } from "../../src/components/TaskDetailPanel";
import "../../src/styles/app.css";
import "./step-progress.css";

const steps = [
  "Reproduce the failing test",
  "Patch the retry handler",
  "Run regression tests",
  "Write the handoff notes",
];
// Each preview action selects a simulated observation, including its own ETA.
const stages = [
  { elapsed: 1, remaining: 11 },
  { elapsed: 3, remaining: 8 },
  { elapsed: 6, remaining: 4 },
  { elapsed: 9, remaining: 2 },
  { elapsed: 11, remaining: null },
] as const;
const minute = 60_000;
const observedAt = Date.now();
const started = observedAt - stages[2].elapsed * minute;
const worker = workerRecord({ name: "build-mini" });
const baseTask = {
  claimedWorkerId: worker.workerId, executorKind: "claude" as const,
  status: "dispatched" as const, workspaceId: "implementation",
  createdAtMs: started, updatedAtMs: started,
  subtree: { total: 1, held: 0, queued: 0, dispatched: 1, finished: 0, cancelled: 0 },
};
const known = taskSummary({ ...baseTask, id: "task_preview_retry", title: "Fix the retry handler", slotId: "slot-1" });
const traceElapsed = 3;
const traceStart = observedAt - traceElapsed * minute;
const unknown = taskSummary({ ...baseTask, id: "task_preview_trace", title: "Investigate flaky tests", executorKind: "codex", slotId: "slot-2", createdAtMs: traceStart, updatedAtMs: traceStart });
const ongoing = "Collect failure traces";
const noop = () => {};
const offlineClient = { current: null };

function Track({ completed }: { completed: number }) {
  return <span className="step-track" aria-hidden="true">{steps.map((name, i) => (
    <i key={name} data-state={i < completed ? "done" : i === completed ? "active" : "waiting"} />
  ))}</span>;
}

function PreviewCard({ task, harness, completed, selected, onSelect }: {
  task: typeof known; harness: ExecutorKind; completed: number; selected: boolean; onSelect: () => void;
}) {
  const planned = task.id === known.id;
  const { elapsed, remaining } = planned ? stages[completed] : { elapsed: traceElapsed, remaining: null };
  const ended = task.status === "finished";
  const current = planned ? steps[completed] ?? "All steps done" : ongoing;
  return (
    <button type="button" className="run-card" data-task-id={task.id} aria-pressed={selected} onClick={onSelect}>
      <span className="run-card-head">
        <span className="run-harness"><HarnessGlyph kind={harness} />{harnessName(harness)}</span>
        <TaskStatusBadge status={task.status} />
      </span>
      <strong className="run-title" title={task.title}>{task.title}</strong>
      <span className="run-action">
        <span title={current}>{current}</span>
        <small aria-label={planned ? `${completed} of ${steps.length} steps done` : "Total steps unknown"}>
          {planned ? `${completed}/${steps.length}` : "Total unknown"}
        </small>
      </span>
      {planned && <Track completed={completed} />}
      <span className="run-timing">
        <span><small>{ended ? "Duration" : "Elapsed"}</small><strong>{elapsed}m</strong></span>
        {!ended && <span><small>Est. left</small><strong>{remaining === null ? "Unknown" : `~${remaining}m`}</strong></span>}
      </span>
    </button>
  );
}

function Progress({ completed, reportedPlan }: {
  completed: number; reportedPlan: boolean;
}) {
  const current = reportedPlan ? steps[completed] : ongoing;
  const waiting = Math.max(0, steps.length - completed - 1);
  return (
    <section className="step-progress step-detail" aria-label="Step progress">
      <header>
        <strong>Progress</strong>
        <span>{reportedPlan ? `${completed}/${steps.length} done` : "Total unknown"}</span>
      </header>
      {reportedPlan ? (
        <>
          <Track completed={completed} />
          <p className="step-counts">{completed} done · {current ? 1 : 0} in progress · {waiting} pending</p>
          <ol className="step-list">
            {steps.map((name, i) => {
              const active = i === completed;
              const done = i < completed;
              const Icon = done ? Check : active ? CircleDot : Circle;
              return (
                <li key={name} data-state={done ? "done" : active ? "active" : "waiting"} aria-current={active ? "step" : undefined}>
                  <Icon size={15} aria-hidden="true" /><span>{name}</span>
                  <small>{done ? "Done" : active ? "In progress" : "Pending"}</small>
                </li>
              );
            })}
          </ol>
        </>
      ) : (
        <p className="step-current">{current ? <><CircleDot size={12} />{current}</> : <><Check size={12} />All steps done</>}</p>
      )}
    </section>
  );
}

function Preview() {
  const [completed, setCompleted] = useState(2);
  const [selected, setSelected] = useState<string | null>(known.id);
  const board = useRef<HTMLDivElement>(null);
  const done = completed === steps.length;
  const end = started + stages[completed].elapsed * minute;
  const primary = done ? {
    ...known, status: "finished" as const, finishedAtMs: end, updatedAtMs: end,
    subtree: { ...known.subtree, dispatched: 0, finished: 1 },
  } : known;
  const tasks = [primary, unknown];
  const summary = tasks.find(task => task.id === selected);
  const hasPlan = selected === known.id;
  const record = summary ? taskRecord(summary) : null;
  if (record) {
    record.claimedAtMs = record.createdAtMs;
    record.run = {
      startedAtMs: record.claimedAtMs, endedAtMs: record.finishedAtMs, executorKind: record.executorKind!,
      model: null, sessionId: null, usage: null,
    };
    record.task.prompt = hasPlan ? "Repair the retry handler and verify the fix against the regression suite." : "Find out why the integration tests fail intermittently.";
    if (hasPlan && done) {
      record.resultMarkdown = "The retry handler now preserves the original request. All 18 regression tests passed.";
      record.resultRecordedAtMs = end;
    }
  }
  function closeInspector() {
    board.current?.querySelector<HTMLElement>(`[data-task-id="${selected}"]`)?.focus();
    setSelected(null);
  }
  return (
    <main className="step-preview">
      <header className="step-preview-bar">
        <div><BrandMark /><strong>Myrlet</strong><span className="step-bar-divider" /><span>Mock preview</span></div>
        <div className="step-controls" aria-label="Simulate planned task progress">
          <button className="button" disabled={!hasPlan || completed === 0} aria-label="Previous step" title="Previous step" onClick={() => setCompleted(completed - 1)}><ArrowLeft size={14} /></button>
          <button className="button" disabled={!hasPlan} onClick={() => setCompleted(done ? 0 : completed + 1)}>
            {done ? "Replay" : completed === steps.length - 1 ? "Finish step" : "Next step"}{done ? <RotateCcw size={13} /> : <ArrowRight size={13} />}
          </button>
        </div>
      </header>
      <div className="step-layout">
        <div className="step-board" ref={board} aria-label="Preview board">
          {tasks.map(task => (
            <PreviewCard key={task.id} task={task} harness={task.executorKind!} selected={task.id === selected}
              completed={completed} onSelect={() => setSelected(task.id)}
            />
          ))}
        </div>
        {summary && record && (
          <div className="step-inspector" onKeyDown={event => {
            if (event.key === "Escape" && !event.defaultPrevented && !event.currentTarget.querySelector("dialog[open]")) closeInspector();
          }}>
            <TaskDetailPanel key={summary.id} selectedTaskId={summary.id} task={record} summary={summary}
              tree={null} loading={false} error={null} onClose={closeInspector} onSelectTask={setSelected}
              onCopyText={(_label, text) => { void navigator.clipboard.writeText(text); }}
              onRetry={noop} onDismissError={noop} clientRef={offlineClient}
              progressPreview={<Progress completed={completed} reportedPlan={hasPlan} />}
            />
          </div>
        )}
      </div>
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<Preview />);
