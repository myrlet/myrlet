/**
 * Shared Task status presentation.
 *
 * The Canvas and List render the icon alone, so the status name and the honest
 * description must survive in `aria-label` and `title`. The Inspector and the
 * status filter menu render the same icon beside the visible status label.
 * `finished` stays neutral and uses a hollow endpoint, never a success check.
 */

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { TaskStatus } from "../api/types";
import { TASK_STATUS_META } from "../format";
import { TaskStatusBadge } from "./StatusBadge";

afterEach(cleanup);

const LABELS: Readonly<Record<TaskStatus, string>> = {
  draft: "Draft",
  held: "Held",
  queued: "Queued",
  dispatched: "Dispatched",
  finished: "Finished",
  cancelled: "Cancelled",
};

const STATUSES = Object.keys(LABELS) as TaskStatus[];

describe("TaskStatusBadge labeled variant", () => {
  it("pairs each 15px icon with its visible status label", () => {
    for (const status of STATUSES) {
      const { container, unmount } = render(<TaskStatusBadge status={status} />);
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
    const { container } = render(<TaskStatusBadge status="dispatched" compact />);
    const badge = container.querySelector(".status-badge");

    expect(badge?.textContent).toBe("Dispatched");
    expect(badge?.getAttribute("data-variant")).toBe("labeled");
    expect(badge?.getAttribute("data-compact")).toBe("true");
    expect(container.querySelector(".status-icon")).not.toBeNull();
  });
});

describe("TaskStatusBadge icon variant", () => {
  it("exposes the status name and description without visible text", () => {
    for (const status of STATUSES) {
      const { container, unmount } = render(
        <TaskStatusBadge status={status} variant="icon" />,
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
    const { container } = render(<TaskStatusBadge status="finished" variant="icon" />);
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
