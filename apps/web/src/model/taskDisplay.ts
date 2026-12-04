/** The one display title for a Task: its title, or the stable short ID. */

import { shortId } from "./shortId";

export function taskDisplayTitle(task: {
  readonly id: string;
  readonly title: string;
}): string {
  return task.title.trim() === "" ? shortId(task.id) : task.title;
}
