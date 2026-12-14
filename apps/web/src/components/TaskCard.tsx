import { Tooltip } from "../shared/ui/Tooltip";
import { ArrowUpRight, Check, Copy, Lock, Paperclip, X } from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";
import { OutputLink } from "./taskDetail/OutputLink";
import { TaskCardStatus } from "./StatusBadge";
import { HarnessGlyph, harnessName } from "./workers/WorkerInventory";
import { formatCount } from "../format";
import type { TaskPresentation } from "../model/taskPresentation";
import type { TaskProgressPresentation } from "../model/taskProgress";

export interface TaskCardProps {
  readonly presentation: TaskPresentation;
  /** A known Slot id, shown as one compact token (By Worker lanes only). */
  readonly slot?: string | null;
  /** Presentational distribution; the surface owns fonts and card height. */
  readonly density?: "compact" | "regular";
}

/** Facts for the interactive wrapper's accessible name, in reading order. */
export function taskCardAriaParts(
  presentation: TaskPresentation,
  extras: {
    readonly descendants?: number;
    readonly descendantFinished?: number;
    readonly dependencies?: number;
    readonly slotLabel?: string | null;
  } = {},
): string[] {
  const parts = [presentation.title, presentation.statusLabel];
  if (extras.descendants !== undefined && extras.descendants > 0) {
    parts.push(`${formatCount(extras.descendants)} ${extras.descendants === 1 ? "descendant" : "descendants"}`);
  }
  if (extras.descendantFinished !== undefined && extras.descendants !== undefined && extras.descendants > 0) {
    parts.push(`${formatCount(extras.descendantFinished)} finished`);
  }
  if (extras.dependencies !== undefined && extras.dependencies > 0) {
    parts.push(`${formatCount(extras.dependencies)} ${extras.dependencies === 1 ? "dependency" : "dependencies"}`);
  }
  if (presentation.signal.ariaText !== presentation.statusLabel) {
    parts.push(presentation.signal.ariaText);
  }
  if (presentation.worker.kind === "assigned") {
    parts.push(presentation.worker.title);
  } else if (presentation.worker.kind === "preferred") {
    parts.push(`Preferred Worker ${presentation.worker.label}, not assigned`);
  } else if (presentation.worker.kind === "unclaimed" && !presentation.routingPending) {
    parts.push("Unclaimed");
  }
  if (extras.slotLabel) {
    parts.push(extras.slotLabel);
  }
  parts.push(`Updated ${presentation.relativeTime}`);
  return parts;
}

/** Slot display label for a Task's raw Slot id (`slot-2` → `Slot 2`). */
export function slotLabel(slotId: string | null): string | null {
  if (slotId === null) return null;
  return `Slot ${slotId.replace(/^slot-/, "")}`;
}

function ProgressMeter({ progress }: { readonly progress: TaskProgressPresentation }) {
  return (
    <span
      className="task-card-steps"
      role="progressbar"
      aria-label="Reported Round steps"
      aria-valuemin={0}
      aria-valuemax={progress.knownSteps}
      aria-valuenow={progress.completedSteps}
      aria-valuetext={progress.ariaText}
    >
      {Array.from({ length: Math.min(progress.knownSteps, 12) }, (_, index) => {
        const filled = index < Math.ceil((progress.completedSteps / Math.max(1, progress.knownSteps)) * Math.min(progress.knownSteps, 12));
        return <span key={index} className="task-card-step" data-state={filled ? "filled" : "pending"} />;
      })}
    </span>
  );
}

function CapabilityDiff({ model }: { model: TaskPresentation }) {
  return (
    <span className="triage-caps">
      {model.missingCapabilities.map(name => (
        <span key={name} className="triage-chip" data-missing title={`Missing capability · ${name}`}>
          <X size={12} aria-hidden />
          <span className="truncate">{name}</span>
        </span>
      ))}
    </span>
  );
}

function CardCopy({ id }: { id: string }) {
  const [feedback, setFeedback] = useState("");
  const timer = useRef<number>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  return (
    <span className="triage-swap">
      <span className="mono">#{id.slice(-6)}</span>
      <Tooltip label="Copy ID">
        <button
          type="button"
          aria-label="Copy ID"
          onClick={async (event) => {
            event.stopPropagation();
            try {
              await navigator.clipboard.writeText(id);
              setFeedback("Copied");
            } catch {
              setFeedback("Failed");
            }
            clearTimeout(timer.current);
            timer.current = window.setTimeout(() => setFeedback(""), 1200);
          }}
        >
          {feedback === "Copied" ? <Check size={13} /> : <Copy size={13} />}
          <span aria-live="polite">{feedback}</span>
        </button>
      </Tooltip>
    </span>
  );
}

function TriageBody({ model: m }: { model: TaskPresentation }) {
  const { progress, downstreamTasks, upstreamTasks, signal } = m;
  // A group finished state is derived from children, so it never shows execution output.
  const status = m.kind === "execution" ? m.status : null;
  if (status === "starting" || status === "running" || status === "idle" || status === "closing") {
    const roundText = m.roundNumber === null ? "" : `Round ${m.roundNumber} · `;
    return (
      <div className="triage-plan">
        {progress.kind === "steps" ? (
          <div className="triage-line mono">
            {roundText}
            {progress.completedSteps}/{progress.knownSteps} steps
            <ProgressMeter progress={progress} />
          </div>
        ) : (
          <span>{m.signal.text}</span>
        )}
        {status === "idle" && !progress.knownSteps && <span className="triage-line">{italicIdle(m)}</span>}
        {!!downstreamTasks.length && (
          <div className="truncate" title={downstreamTasks[0].title}>
            ↳ Blocks: {downstreamTasks[0].title}
            {downstreamTasks.length > 1 && ` +${downstreamTasks.length - 1}`}
          </div>
        )}
      </div>
    );
  }
  const first = upstreamTasks[0];
  const rounds = first?.rounds;
  return (
    <>
      <div className="triage-excerpt">{status === "finished" ? m.resultExcerpt : m.promptExcerpt}</div>
      {status === "finished" ? (
        <div className="triage-line">
          {m.links.length > 0 && <OutputLink compact link={m.links[0]} />}
          {m.links.length > 1 && `+${m.links.length - 1}`}
          {!!m.totalArtifacts && (
            <span className="triage-chip">
              <Paperclip size={12} />
              {m.totalArtifacts} {m.totalArtifacts === 1 ? "file" : "files"}
              {m.imageCount > 0 && ` (${m.imageCount} img)`}
            </span>
          )}
        </div>
      ) : status === "queued" && !m.routingPending && m.missingCapabilities.length ? (
        <CapabilityDiff model={m} />
      ) : status === "held" && first ? (
        <span className="triage-chip" title={first.title}>
          <Lock size={12} />
          <span className="truncate">Blocked by: {first.title}</span>
          {!!rounds?.knownSteps && ` · ${rounds.completedSteps}/${rounds.knownSteps}`}
        </span>
      ) : status === "draft" ? null : (
        <span className="truncate" title={signal.ariaText}>
          {signal.text}
        </span>
      )}
    </>
  );
}

/** One plain reading of Idle for a card; never "finished" or "waiting". */
function italicIdle(m: TaskPresentation): string {
  if (m.worker.online === false) return "Idle · Worker offline";
  return "Idle · holding the claim between Rounds";
}

export const TaskCard = memo(function TaskCard({
  presentation: m,
  slot,
  density,
}: TaskCardProps) {
  const { worker, executorKind } = m;
  const status = m.kind === "execution" ? m.status : null;
  const facts = status === "finished"
    ? [m.progress.knownSteps > 0 && `${m.progress.completedSteps}/${m.progress.knownSteps} steps`, m.duration].filter(Boolean).join(" · ")
    : status === "held" ? m.requiredCapabilities[0] : null;
  return (
    <div
      className="triage flex min-w-0 flex-1 flex-col text-secondary"
      data-density={density}
      data-status={m.status}
      data-kind={m.kind}
    >
      <div className="triage-head">
        <TaskCardStatus state={m} />
        <span>{m.statusLabel}</span>
        <span className="triage-owner truncate" title={worker.title} data-kind={worker.kind}>
          {slot ?? (m.routingPending ? "…" : worker.kind === "preferred" ? `Pref ${worker.label}` : worker.label)}
          {worker.kind === "assigned" && worker.online === false && " · offline"}
        </span>
        <CardCopy id={m.id} />
      </div>
      <div className="triage-title mt-2 line-clamp-2 leading-[1.35] font-semibold text-ink" title={m.title}>
        {m.title}
      </div>
      <div className="triage-body mt-2.5 grid gap-2">
        <TriageBody model={m} />
      </div>
      <div className="triage-footer mt-auto flex items-center gap-1 pt-2 text-muted">
        {executorKind && (
          <span className="triage-executor">
            <HarnessGlyph kind={executorKind} />
            {harnessName(executorKind)}
          </span>
        )}
        {facts && <span className="truncate" title={facts}>
          {executorKind && "· "}
          {facts}
        </span>}
        <span className="triage-swap">
          <span>{m.relativeTime}</span>
          <Tooltip label="Open workbench">
            <button className="open-label" type="button" tabIndex={-1} aria-label="Open workbench">
              Open <ArrowUpRight size={12} />
            </button>
          </Tooltip>
        </span>
      </div>
    </div>
  );
});
