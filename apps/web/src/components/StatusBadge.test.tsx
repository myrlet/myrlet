/** Shared status labels, including cards and icon-only controls. */

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { TaskStatus } from "../api/types";
import { TASK_STATUS_META } from "../format";
import { TaskCardStatus, TaskStatusBadge } from "./StatusBadge";

afterEach(cleanup);

const LABELS: Readonly<Record<TaskStatus, string>> = {
  draft: "Draft",
  held: "Held",
  queued: "Queued",
  starting: "Starting",
  running: "Running",
  idle: "Idle",
  closing: "Closing",
  finished: "Finished",
  failed: "Failed",
  cancelled: "Cancelled",
};

const STATUSES = Object.keys(LABELS) as TaskStatus[];

describe("TaskCardStatus", () => {
  it("keeps a visible name with each execution mark as the status changes", () => {
    const card = (status: TaskStatus) => <TaskCardStatus state={status} />;
    const view = render(card("running"));
    const marker = view.container.querySelector(".task-card-status");
    for (const status of STATUSES) {
      view.rerender(card(status));
      expect(marker?.textContent).toBe(LABELS[status]);
      expect(marker?.querySelector("svg")?.getAttribute("data-status")).toBe(status);
    }
  });

});

describe("TaskStatusBadge labeled variant", () => {
  it("pairs each 15px icon with its visible status label", () => {
    for (const status of STATUSES) {
      const { container, unmount } = render(<TaskStatusBadge state={status} />);
      const badge = container.querySelector(".status-badge");
      const icon = container.querySelector(`svg.status-icon[data-status="${status}"]`);

      expect(badge?.getAttribute("data-variant")).toBe("labeled");
      expect(badge?.querySelector(".status-label")?.textContent).toBe(LABELS[status]);
      expect(icon?.getAttribute("width")).toBe("15");
      expect(icon?.getAttribute("height")).toBe("15");
      unmount();
    }
  });

  it("keeps the status label visible in compact relation badges", () => {
    const { container } = render(<TaskStatusBadge state="running" compact />);
    const badge = container.querySelector(".status-badge");

    expect(badge?.textContent).toBe("Running");
    expect(badge?.getAttribute("data-variant")).toBe("labeled");
    expect(badge?.getAttribute("data-compact")).toBe("true");
    expect(container.querySelector(".status-icon")).not.toBeNull();
  });
});

describe("TaskStatusBadge icon variant", () => {
  it("exposes the status name and description without visible text", () => {
    for (const status of STATUSES) {
      const { container, unmount } = render(
        <TaskStatusBadge state={status} variant="icon" />,
      );
      const badge = container.querySelector(".status-badge");
      const meta = TASK_STATUS_META[status];

      expect(badge?.getAttribute("data-variant")).toBe("icon");
      expect(badge?.getAttribute("role")).toBe("img");
      expect(badge?.getAttribute("aria-label")).toBe(LABELS[status]);
      expect(badge?.getAttribute("title")).toBe(`${LABELS[status]} — ${meta.description}`);
      expect(badge?.textContent).toBe("");
      expect(container.querySelector(".status-label")).toBeNull();
      expect(container.querySelector(`svg.status-icon[data-status="${status}"]`)).not.toBeNull();
      unmount();
    }
  });

  it("renders finished with its circular check icon and terminal metadata", () => {
    const { container } = render(<TaskStatusBadge state="finished" variant="icon" />);
    const badge = container.querySelector(".status-badge");
    const icon = container.querySelector('svg.status-icon[data-status="finished"]');

    expect(badge?.getAttribute("data-tone")).toBe("finished");
    expect(badge?.getAttribute("data-terminal")).toBe("true");
    expect(icon).not.toBeNull();
    expect(icon?.querySelector("circle")).not.toBeNull();
    expect(icon?.querySelector("path")).not.toBeNull();
  });

  it("keeps the protocol enum values unchanged", () => {
    expect(Object.keys(TASK_STATUS_META).sort()).toEqual(Object.keys(LABELS).sort());
  });
});
