/**
 * Shared Task status presentation for every surface.
 *
 * One deliberately drawn 16px inline SVG set carries the nine Hub states in
 * `currentColor`: `draft` = a dashed pencil-like square, `held` = two dependency
 * lines converging on a vertical gate, `queued` = three receding stack rows,
 * `starting` = a hollow chevron with a stem, `running` = a solid rightward
 * chevron, `idle` = a paused double bar, `closing` = a downward drain arrow,
 * `finished` = a line ending in a hollow square endpoint, and `cancelled` = a
 * diagonal cross. Only `running` is filled; the rest stay outlined. Icons are
 * static: no pulse, glow, or ambient motion. `finished` keeps the neutral tone
 * and an endpoint mark, never a check or a green success verdict; `idle` is a
 * pause mark, never a check.
 *
 * The Canvas and List render `icon` only; the English name stays in
 * `aria-label` and the description in `title`. The Inspector and the status
 * filter menu render `labeled` so operators can learn the icon-to-state
 * mapping from visible text.
 *
 * Worker connectivity keeps its own hairline dot and pill frame.
 */

import type { TaskState, TaskStatus, WorkerApprovalStatus } from "../api/types";
import { taskStateMeta } from "../format";

const marks = {
  /* Dashed square + baseline — captured but not released for execution. */
  draft: (
    <>
      <rect x={3.6} y={3.6} width={8.8} height={8.8} rx={1.4} strokeDasharray="2.2 2" strokeWidth={1.5} />
      <path d="M5.4 10.4h5.2" strokeWidth={1.5} />
    </>
  ),
  /* Dashed hollow ring — matches the transparent dashed Held card. */
  held: (
    <circle
      cx={8}
      cy={8}
      r={5.75}
      strokeDasharray="2.7 2.3"
      strokeWidth={1.6}
    />
  ),
  /* Solid hollow ring — ready to be claimed. */
  queued: <circle cx={8} cy={8} r={5.75} strokeWidth={1.7} />,
  /* Hollow ring + leading stem — claimed, execution not begun. */
  starting: (
    <>
      <circle cx={8} cy={8} r={5.75} strokeWidth={1.55} />
      <path d="M5.5 8h1.6" strokeWidth={1.5} />
    </>
  ),
  /* Outer ring + 3/4 progress sector — unmistakably in progress even in grayscale. */
  running: (
    <>
      <circle cx={8} cy={8} r={5.75} strokeWidth={1.55} />
      <path d="M8 4.25 A3.75 3.75 0 1 1 4.25 8 L8 8 Z" fill="currentColor" stroke="none" />
    </>
  ),
  /* Ring + pause bars — availability between Rounds, not completion. */
  idle: (
    <>
      <circle cx={8} cy={8} r={5.75} strokeWidth={1.55} />
      <path d="M6.6 6v4M9.4 6v4" strokeWidth={1.5} />
    </>
  ),
  /* Ring + downward-drain arrow — accepted work is closing out. */
  closing: (
    <>
      <circle cx={8} cy={8} r={5.75} strokeWidth={1.55} />
      <path d="M8 5.4v3.4M6.6 7.6 8 9l1.4-1.4" strokeWidth={1.5} />
    </>
  ),
  /* Soft filled circle + crisp check — neutral slate tone (no green success verdict). */
  finished: (
    <>
      <circle cx={8} cy={8} r={6.25} fill="currentColor" fillOpacity={0.16} stroke="currentColor" strokeWidth={1.35} />
      <path d="M5.4 8.2 7.15 9.95 10.75 6.35" strokeWidth={1.75} />
    </>
  ),
  /* Neutral ring + 45° slash — matches the diagonal-hatched Cancelled card. */
  cancelled: (
    <>
      <circle cx={8} cy={8} r={5.75} strokeWidth={1.55} />
      <path d="M4.2 11.8 11.8 4.2" strokeWidth={1.55} />
    </>
  ),
} satisfies Record<TaskStatus, React.ReactElement>;

/**
 * Fixed status anchor shared by the Atlas and the Slot grid. A coordination
 * state draws its tone's mark; its label names the group.
 */
export function TaskCardStatus({ state, className = "", children }: {
  readonly state: TaskState;
  readonly className?: string;
  readonly children?: React.ReactNode;
}) {
  const { label, tone } = taskStateMeta(state);
  return <span className={`task-card-status ${className}`} data-status={tone} data-kind={state.kind} aria-label={label} title={label}>
    {children ?? <TaskStatusIcon status={tone} size={12} />}
  </span>;
}

export function TaskStatusIcon({
  status,
  size = 15,
}: {
  readonly status: TaskStatus;
  readonly size?: number;
}) {
  return (
    <svg
      className="status-icon"
      data-status={status}
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.6}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {marks[status]}
    </svg>
  );
}

export interface TaskStatusBadgeProps {
  /** The served pair; a coordination state reuses its tone's mark with a group label. */
  state: TaskState;
  /**
   * `labeled` pairs the icon with the visible English label; `icon` renders a
   * 16px icon whose English name lives in `aria-label` and `title`.
   */
  variant?: "labeled" | "icon";
  /** Smaller label for dense relation rows; the icon stays 16px. */
  compact?: boolean;
}

export function TaskStatusBadge({
  state,
  variant = "labeled",
  compact = false,
}: TaskStatusBadgeProps) {
  const meta = taskStateMeta(state);

  if (variant === "icon") {
    return (
      <span
        className="status-badge"
        data-variant="icon"
        data-tone={meta.tone}
        data-terminal={meta.terminal}
        data-kind={state.kind}
        role="img"
        aria-label={meta.label}
        title={`${meta.label} — ${meta.description}`}
      >
        <TaskStatusIcon status={meta.tone} />
      </span>
    );
  }

  return (
    <span
      className="status-badge"
      data-variant="labeled"
      data-tone={meta.tone}
      data-terminal={meta.terminal}
      data-compact={compact ? "true" : undefined}
      data-kind={state.kind}
      title={meta.description}
    >
      <TaskStatusIcon status={meta.tone} />
      <span className="status-label">{meta.label}</span>
    </span>
  );
}

export interface WorkerStatusBadgeProps {
  online: boolean;
  revoked: boolean;
  approval: WorkerApprovalStatus;
}

/**
 * Worker connectivity badge: a hairline status dot plus an explicit label.
 * A revoked credential always wins. A pending Worker is connected but not yet
 * admitted to scheduling, so it reads "Awaiting approval", never "Online".
 */
export function WorkerStatusBadge({ online, revoked, approval }: WorkerStatusBadgeProps) {
  const state = revoked
    ? {
        tone: "revoked",
        label: "Revoked",
        description: "Credential revoked; this Worker can no longer connect to the Hub.",
      }
    : approval === "pending"
      ? {
          tone: "pending",
          label: "Awaiting approval",
          description: "This Worker needs Admin approval before it can receive work.",
        }
      : online
        ? {
            tone: "online",
            label: "Online",
            description: "Connected to the Hub and authenticated.",
          }
        : {
            tone: "offline",
            label: "Offline",
            description: "Not currently connected to the Hub.",
          };

  return (
    <span className="status-badge" data-tone={state.tone} title={state.description}>
      <span className="connection-dot" aria-hidden="true" />
      <span className="status-label">{state.label}</span>
    </span>
  );
}
