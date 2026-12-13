import { Tooltip } from "../shared/ui/Tooltip";
import { ArrowUpRight, Check, Copy, GitPullRequest, CircleDot, Link, Lock, Paperclip, X } from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";
import { TaskCardStatus } from "./StatusBadge";
import { HarnessGlyph, harnessName } from "./workers/WorkerInventory";
import { formatCount } from "../format";
import type { TaskPresentation, TaskProgressPresentation } from "../model/taskPresentation";

export interface TaskCardProps {
  readonly presentation: TaskPresentation;
  /** The surrounding worker lane already names its claimant. */
  readonly inWorkerLane?: boolean;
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
  } else if (!presentation.routingPending) {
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

function ProgressSegments({ progress }: { readonly progress: TaskProgressPresentation }) {
  return (
    <span
      className="task-card-steps"
      role="progressbar"
      aria-label="Progress"
      aria-valuemin={0}
      aria-valuemax={progress.totalSteps}
      aria-valuenow={progress.resolvedSteps}
      aria-valuetext={progress.ariaText}
    >
      {progress.segments.map((state, index) => (
        <span key={index} className="task-card-step" data-state={state} />
      ))}
    </span>
  );
}

function CapabilityDiff({ model }: { model: TaskPresentation }) {
  return (
    <span className="triage-caps">
      {model.requiredCapabilities.map((name) => {
        const missing = model.missingCapabilities.includes(name);
        const Icon = missing ? X : Check;
        return (
          <span
            key={name}
            className="triage-chip"
            data-missing={missing || undefined}
            title={`${missing ? "Missing capability" : "Available"} · ${name}`}
          >
            <Icon size={12} aria-hidden />
            <span className="truncate">{name}</span>
          </span>
        );
      })}
    </span>
  );
}

export function OutputLink({ link, compact = false }: { link: TaskPresentation["links"][number]; compact?: boolean }) {
  const pr = link.kind === "github_pr";
  const Icon = pr ? GitPullRequest : link.kind === "github_issue" ? CircleDot : Link;
  return (
    <a
      href={link.url}
      target="_blank"
      rel="noopener noreferrer"
      className="triage-chip output-link"
      data-pr={pr || undefined}
      title={link.url}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      <Icon size={13} />
      <span className="truncate">
        {compact ? link.shortLabel : link.fullLabel}
        {!compact && pr && link.title && ` · ${link.title}`}
      </span>
      <ArrowUpRight size={12} />
    </a>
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

function compactMinutes(minutes: number) {
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return hours >= 24 || !rest ? `${Math.round(minutes / 60)}h` : `${hours}h ${rest}m`;
}

function TriageBody({ model: m }: { model: TaskPresentation }) {
  const { status, progress, activeStep, downstreamTasks, upstreamTasks, signal } = m;
  if (status === "dispatched")
    return (
      <div className="triage-plan">
        {progress.kind === "steps" ? (
          <div className="triage-line mono">
            {progress.resolvedSteps}/{progress.totalSteps} steps
            <ProgressSegments progress={progress} />
          </div>
        ) : (
          <span>{m.worker.online === false ? "Worker offline · last observed" : "Running…"}</span>
        )}
        {activeStep && (
          <div className="triage-line">
            <span className="truncate" title={activeStep.title}>
              • Step {activeStep.index}: {activeStep.title}
            </span>
            {m.elapsedMin !== null && (
              <span
                className="pace-label mono"
                data-overrun={m.isOverrun}
                title={`${m.elapsedMin}m elapsed${activeStep.estimateMin == null ? "" : ` / estimated ${activeStep.estimateMin}m`}`}
              >
                {compactMinutes(m.elapsedMin)}{activeStep.estimateMin != null && ` / ${compactMinutes(activeStep.estimateMin)}`}
              </span>
            )}
          </div>
        )}
        {!!downstreamTasks.length && (
          <div className="truncate" title={downstreamTasks[0].title}>
            ↳ Blocks: {downstreamTasks[0].title}
            {downstreamTasks.length > 1 && ` +${downstreamTasks.length - 1}`}
          </div>
        )}
      </div>
    );
  const first = upstreamTasks[0];
  const summary = first?.progressSummary;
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
          {!!summary?.totalSteps && ` · ${summary.resolvedSteps}/${summary.totalSteps}`}
        </span>
      ) : (
        <span className="truncate" title={signal.ariaText}>
          {signal.text}
        </span>
      )}
    </>
  );
}

function footerFacts(m: TaskPresentation, inLane: boolean) {
  const { status, progress, timeout, tokens, activityCount, worker } = m;
  switch (status) {
    case "dispatched":
      return [
        !inLane && worker.slotId,
        `${activityCount} ${activityCount === 1 ? "event" : "events"}`,
        tokens != null && `${formatCount(tokens)} tok`,
      ];
    case "finished":
      return [progress.totalSteps > 0 && `${progress.resolvedSteps}/${progress.totalSteps} steps`, m.duration];
    case "queued":
      return [timeout && `timeout ${timeout}`];
    case "held":
      return [m.requiredCapabilities[0]];
    case "draft":
      return [!m.routingPending && (worker.kind === "preferred" ? `Pref ${worker.label}` : "Unclaimed")];
    case "cancelled":
      return [];
  }
}

export const TaskCard = memo(function TaskCard({
  presentation: m,
  slot,
  inWorkerLane = false,
  density,
}: TaskCardProps) {
  const { worker, status, executorKind } = m;
  const facts = footerFacts(m, inWorkerLane).filter(Boolean).join(" · ");
  return (
    <div className="triage flex min-w-0 flex-1 flex-col text-secondary" data-density={density} data-status={status}>
      <div className="triage-head">
        <TaskCardStatus status={status} />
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
        <span className="truncate" title={facts}>
          {executorKind && facts && "· "}
          {facts}
        </span>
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
