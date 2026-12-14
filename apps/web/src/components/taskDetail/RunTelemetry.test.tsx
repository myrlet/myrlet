import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { RunEndOutcome } from "../../api/types";
import { emptyRoundStats, makeTaskRecord } from "../../test/fixtures";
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

  it("keeps unreported Round usage absent rather than zero", () => {
    render(<RunTelemetry task={taskWithOutcome("completed")} />);
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByText("usage not reported")).toBeTruthy();
  });
});

it("scales the active bar independently from millions of cached tokens and hides zero values", () => {
  const task = makeTaskRecord("run", {
    run: {
      executorKind: "codex",
      model: null,
      sessionId: null,
      startedAtMs: 10,
      endedAtMs: 20,
    },
    rounds: emptyRoundStats({
      observed: 1,
      settled: 1,
      usage: {
        inputTokens: 600,
        outputTokens: 300,
        reasoningTokens: 150,
        cacheReadTokens: 37_400_000,
        cacheWriteTokens: 0,
      },
    }),
  });
  render(<RunTelemetry task={task} />);
  fireEvent.click(screen.getByText("Details"));
  expect(screen.getByText("1,050 tok")).toBeTruthy();
  const bar = screen.getByLabelText("Token composition").querySelector(".usage-bar")!;
  expect(Array.from(bar.children, (el) => (el as HTMLElement).style.flexGrow)).toEqual(["600", "300", "150"]);
  expect(screen.getByText("37.4M").title).toBe("37,400,000");
  expect(screen.queryByText("Cache write")).toBeNull();
});
