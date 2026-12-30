import { useLayoutEffect, useRef } from "react";
import type { TaskPresentation } from "../model/taskPresentation";
import { age } from "../model/dispatch";
import { useDispatchSelector } from "../state/DispatchContext";
import { formatDurationMs } from "../format";
import { stepPace } from "./taskDetail/planSegments";

/** The plan scrolls independently so that a new step never displaces neighbouring tasks. */
export function CardReadout({ model }: { model: TaskPresentation }) {
  const tools = useDispatchSelector((s) => s.observations.get(model.id)?.tools);
  const plan = model.currentPlan;
  const list = useRef<HTMLDivElement>(null);
  const current = plan?.steps.find(s => s.status === "running" || s.status === "blocked")?.index;
  useLayoutEffect(() => {
    const node = list.current;
    const row = node?.querySelector<HTMLElement>('[data-phase="running"], [data-phase="blocked"]');
    if (node && row) node.scrollTop = Math.max(0, row.offsetTop - row.offsetHeight);
  }, [current, plan?.number]);
  return <div className="card-readout">
    {plan?.steps.length ? <div ref={list} className="card-step-list" tabIndex={0} aria-label={`Round ${plan.number} · actual / estimate`}
      onPointerDown={e => e.stopPropagation()}>
      {plan.steps.map(step => {
        const end = step.endedAtMs ?? (step.status === "running" ? model.nowMs : null);
        const actual = step.startedAtMs != null && end != null && end >= step.startedAtMs ? age(end - step.startedAtMs) : "—";
        return <div key={step.index} data-phase={step.status} data-late={stepPace(step, model.nowMs).isOverrun || undefined}>
          <span className="truncate" title={`${step.status} · ${step.title}`}>{step.title}</span>
          <span title="Actual / estimated time">{actual} / {step.estimateMin > 0 ? `${step.estimateMin}m` : "—"}</span>
        </div>;
      })}
    </div> : <span className="triage-line">{model.roundNumber != null ? `Round ${model.roundNumber} · running` : "Running"}</span>}
    {tools && tools.length > 0 && <div className="card-tools" aria-label="Latest tool calls">
      {tools.map(tool => <div key={tool.seq} data-error={tool.error || undefined}>
        <span className="truncate" title={tool.summary}>{tool.summary}</span>
        <span>{formatDurationMs(tool.durationMs) ?? tool.status}</span>
      </div>)}
    </div>}
  </div>;
}
