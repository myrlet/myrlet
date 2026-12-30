import type { TaskStatus } from "../api/types";

/** Visual emphasis only; Idle still holds its claim and Failed is terminal. */
export function taskSalience(status: TaskStatus): "live" | "attention" | "waiting" | "settled" {
  switch (status) {
    case "running":
    case "starting":
    case "closing":
      return "live";
    case "failed":
    case "held":
      return "attention";
    case "idle":
    case "queued":
    case "draft":
      return "waiting";
    case "finished":
    case "cancelled":
      return "settled";
  }
}
