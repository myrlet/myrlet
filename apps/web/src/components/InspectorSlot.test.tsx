/**
 * UI-17: the peek drawer and the expanded workbench are the same Task detail
 * instance, so toggling the workbench never remounts the panel and never loses
 * the open Activity tab.
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect, useRef } from "react";
import { afterEach, describe, expect, it } from "vitest";

import { makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { useInspectorPanel } from "../state/useInspectorPanel";
import { InspectorSlot } from "./InspectorSlot";

afterEach(cleanup);

const TASK = makeTaskRecord("task-inspector", {
  status: "finished",
  task: { ...makeTaskRecord("template").task, title: "Inspector Task" },
});

function Harness() {
  const inspector = useInspectorPanel({
    backgroundRef: useRef<HTMLDivElement | null>(null),
  });
  useEffect(() => {
    inspector.reveal();
  }, []);

  return (
    <>
      <button type="button" onClick={inspector.expand}>
        Expand panel
      </button>
      <button type="button" onClick={inspector.collapse}>
        Collapse panel
      </button>
      <InspectorSlot
        inspector={inspector}
        selectedTaskId={TASK.id}
        selectedSummary={makeSnapshot(TASK.id, { status: TASK.status })}
        selectedTask={TASK}
        selectedTree={null}
        loading={false}
        error={null}
        tasks={[]}
        workers={[]}
        onSelectTask={() => undefined}
        onClearSelection={() => undefined}
        onCopyText={() => undefined}
        onRetrySelected={() => undefined}
        onDismissError={() => undefined}
        onOpenWorkers={() => undefined}
        clientRef={{ current: null }}
        onOpenReport={() => undefined}
      />
    </>
  );
}

describe("InspectorSlot workbench", () => {
  it("keeps the open Activity tab when the panel expands and collapses", () => {
    render(<Harness />);

    const activityTab = screen.getByRole("tab", { name: /Activity/ });
    fireEvent.click(activityTab);
    expect(activityTab.getAttribute("aria-selected")).toBe("true");

    fireEvent.click(screen.getByRole("button", { name: "Expand panel" }));
    expect(document.querySelector(".inspector-slot-workbench")).not.toBeNull();
    expect(
      screen.getByRole("tab", { name: /Activity/ }).getAttribute("aria-selected"),
    ).toBe("true");

    fireEvent.click(screen.getByRole("button", { name: "Collapse panel" }));
    expect(document.querySelector(".inspector-slot-workbench")).toBeNull();
    expect(
      screen.getByRole("tab", { name: /Activity/ }).getAttribute("aria-selected"),
    ).toBe("true");
  });
});
