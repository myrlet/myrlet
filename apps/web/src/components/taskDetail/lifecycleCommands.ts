/**
 * Copy-only CLI lifecycle shortcuts for Task Detail.
 *
 * The Web UI never mutates a Task. This module derives, for the Task's current
 * status, only commands the CLI reference supports: manual release of a
 * `draft`, cancellation of any non-terminal Task, and a business retry that
 * submits a new Task for a terminal one. A `held` Task waits on its
 * dependencies; there is no release command to copy for it.
 *
 * Every argument is single-quote escaped for a POSIX shell. The strings are
 * never executed from the browser.
 */

import type { TaskRecord } from "../../api/types";

export interface LifecycleCommand {
  readonly key: "trigger" | "cancel" | "retry";
  readonly label: string;
  readonly detail: string;
  readonly command: string;
}

export interface LifecycleCommandState {
  readonly commands: readonly LifecycleCommand[];
  /** A status fact that explains why no release command exists. */
  readonly note: string | null;
}

/** Quote one shell argument with POSIX single quotes; embedded quotes are escaped. */
export function shellQuote(value: string): string {
  return `'${value.replace(/'/g, `'\\''`)}'`;
}

export function lifecycleCommands(
  task: Pick<TaskRecord, "id" | "status">,
): LifecycleCommandState {
  const target = shellQuote(task.id);
  const terminal = task.status === "finished" || task.status === "cancelled";
  const commands: LifecycleCommand[] = [];

  if (task.status === "draft") {
    commands.push({
      key: "trigger",
      label: "Trigger draft",
      detail: "Release this draft; readiness decides queued or held.",
      command: `myrlet trigger ${target}`,
    });
  }
  if (!terminal) {
    commands.push({
      key: "cancel",
      label: "Cancel Task",
      detail: "Cancel any non-terminal Task.",
      command: `myrlet cancel ${target}`,
    });
  }
  if (terminal) {
    commands.push({
      key: "retry",
      label: "Retry as a new Task",
      detail: "Submit a new Task with the same definition; this Task is unchanged.",
      command: `myrlet retry ${target}`,
    });
  }

  return {
    commands,
    note:
      task.status === "held"
        ? "Held · waits on its dependencies; no release command applies."
        : null,
  };
}
