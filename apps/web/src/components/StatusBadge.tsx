/**
 * Shared Task status presentation for every surface.
 *
 * One deliberately drawn 16px inline SVG set carries the five Hub states in
 * `currentColor`: `held` = two dependency lines converging on a vertical gate,
 * `queued` = three receding stack rows, `dispatched` = a solid rightward
 * chevron, `finished` = a line ending in a hollow square endpoint, and
 * `cancelled` = a diagonal cross. Only `dispatched` is filled; the rest stay
 * outlined. Icons are static: no pulse, glow, or ambient motion. `finished`
 * keeps the neutral tone and an endpoint mark, never a check or a green
 * success verdict.
 *
 * The Canvas and List render `icon` only; the Chinese name stays in
 * `aria-label` and the description in `title`. The Inspector and the status
 * filter menu render `labeled` so operators can learn the icon-to-state
 * mapping from visible text.
 *
 * Worker connectivity keeps its own hairline dot and pill frame.
 */

import type { TaskStatus, WorkerApprovalStatus } from "../api/types";
import { TASK_STATUS_META } from "../format";

const marks = {
  held: <path d="M2 3v1.5A3.5 3.5 0 0 0 5.5 8H12M2 13v-1.5A3.5 3.5 0 0 1 5.5 8M13 3v10" />,
  queued: <path d="M2 4h12M2 8h8M2 12h4.5" />,
  dispatched: <path d="M2 2.5h5.5l6 5.5-6 5.5H2L8 8Z" fill="currentColor" stroke="none" />,
  finished: (
    <>
      <path d="M1.5 8h6.75" />
      <rect x="8.5" y="5" width="6" height="6" rx="0.75" />
    </>
  ),
  cancelled: <path d="m3.5 3.5 9 9m0-9-9 9" strokeWidth={2} />,
} satisfies Record<TaskStatus, React.ReactElement>;

export function TaskStatusIcon({ status }: { readonly status: TaskStatus }) {
  return (
    <svg
      className="status-icon"
      data-status={status}
      width={16}
      height={16}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {marks[status]}
    </svg>
  );
}

export interface TaskStatusBadgeProps {
  status: TaskStatus;
  /**
   * `labeled` pairs the icon with the visible Chinese label; `icon` renders a
   * 16px icon whose Chinese name lives in `aria-label` and `title`.
   */
  variant?: "labeled" | "icon";
  /** Smaller label for dense relation rows; the icon stays 16px. */
  compact?: boolean;
}

export function TaskStatusBadge({
  status,
  variant = "labeled",
  compact = false,
}: TaskStatusBadgeProps) {
  const meta = TASK_STATUS_META[status];

  if (variant === "icon") {
    return (
      <span
        className="status-badge"
        data-variant="icon"
        data-tone={meta.tone}
        data-terminal={meta.terminal}
        role="img"
        aria-label={meta.label}
        title={`${meta.label} — ${meta.description}`}
      >
        <TaskStatusIcon status={status} />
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
      title={meta.description}
    >
      <TaskStatusIcon status={status} />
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
