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
import { COORDINATION_STATE_META, TASK_STATUS_META } from "../format";
import { TaskStatusBadge } from "./StatusBadge";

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
  cancelled: "Cancelled",
};

const STATUSES = Object.keys(LABELS) as TaskStatus[];

describe("TaskStatusBadge labeled variant", () => {
  it("pairs each 15px icon with its visible status label", () => {
    for (const status of STATUSES) {
      const { container, unmount } = render(<TaskStatusBadge state={{ kind: "execution", status }} />);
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
    const { container } = render(<TaskStatusBadge state={{ kind: "execution", status: "running" }} compact />);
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
        <TaskStatusBadge state={{ kind: "execution", status }} variant="icon" />,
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
    const { container } = render(<TaskStatusBadge state={{ kind: "execution", status: "finished" }} variant="icon" />);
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
    expect(Object.keys(COORDINATION_STATE_META).sort()).toEqual(["active", "finished", "pending"]);
  });
});

describe("TaskStatusBadge coordination states", () => {
  it("names the group so a finished group never reads as a finished execution", () => {
    const { container } = render(
      <TaskStatusBadge state={{ kind: "coordination", status: "finished" }} variant="icon" />,
    );
    const badge = container.querySelector(".status-badge");

    expect(badge?.getAttribute("aria-label")).toBe("Group finished");
    expect(badge?.getAttribute("aria-label")).not.toBe(LABELS.finished);
    expect(badge?.getAttribute("data-kind")).toBe("coordination");
    expect(badge?.getAttribute("title")).toContain("Derived by the Hub from its children");
  });

  it("labels pending and active groups without execution wording", () => {
    for (const [status, label] of [["pending", "Group pending"], ["active", "Group active"]] as const) {
      const { container, unmount } = render(<TaskStatusBadge state={{ kind: "coordination", status }} />);
      expect(container.querySelector(".status-label")?.textContent).toBe(label);
      unmount();
    }
  });
});
