import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { RunEndOutcome } from "../../api/types";
import { makeTaskRecord } from "../../test/fixtures";
import { RunTelemetry } from "./RunTelemetry";

afterEach(cleanup);

function taskWithOutcome(endOutcome: RunEndOutcome | null) {
  return makeTaskRecord("run-outcome", {
    status: "finished",
    run: {
      executorKind: "claude",
      model: "claude-test",
      sessionId: "session-1",
      startedAtMs: 1_000,
      endedAtMs: 2_000,
      endOutcome,
      usage: null,
    },
  });
}

describe("RunTelemetry", () => {
  it("shows how the final native turn ended as an observation", () => {
    render(<RunTelemetry task={taskWithOutcome("failed")} />);
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByText("Outcome")).toBeTruthy();
    expect(screen.getByText("Failed")).toBeTruthy();
  });

  it("omits the ending when no conclusive native outcome was observed", () => {
    render(<RunTelemetry task={taskWithOutcome(null)} />);
    expect(screen.queryByText("Outcome")).toBeNull();
    expect(screen.queryByText("Completed")).toBeNull();
  });

  it("labels an explicit interruption without implying Task success", () => {
    render(<RunTelemetry task={taskWithOutcome("interrupted")} />);
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByText("Interrupted")).toBeTruthy();
  });
});
