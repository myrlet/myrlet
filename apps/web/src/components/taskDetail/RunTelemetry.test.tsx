import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { RunEndOutcome } from "../../api/types";
import { emptyRoundStats, makeTaskRecord } from "../../test/fixtures";
import { RunTelemetry } from "./RunTelemetry";
import { RoundUsage } from "./TokenUsage";

const copy = vi.fn();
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
    render(<RunTelemetry onCopyText={copy} task={taskWithOutcome("failed")} />);
    expect(screen.getByText("Last harness turn")).toBeTruthy();
    expect(screen.getByText("Failed")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Copy harness session ID" }));
    expect(copy).toHaveBeenCalledWith("Harness session ID", "session-1");
  });

  it("omits the ending when no conclusive native outcome was observed", () => {
    render(<RunTelemetry onCopyText={copy} task={taskWithOutcome(null)} />);
    expect(screen.queryByText("Last harness turn")).toBeNull();
    expect(screen.queryByText("Completed")).toBeNull();
  });

  it("labels an explicit interruption without implying Task success", () => {
    render(<RunTelemetry onCopyText={copy} task={taskWithOutcome("interrupted")} />);
    expect(screen.getByText("Interrupted")).toBeTruthy();
  });

  it("keeps unreported Round usage absent rather than zero", () => {
    render(<RunTelemetry onCopyText={copy} task={taskWithOutcome("completed")} />);
    expect(screen.queryByText("Not reported")).toBeNull();
    expect(screen.queryByRole("heading", { name: /Usage/ })).toBeNull();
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
  render(<RunTelemetry onCopyText={copy} task={task} />);
  expect(screen.getByText("37.4M tok").title).toBe("37,400,900 tokens");
  const bar = screen.getByLabelText("Token composition").querySelector(".usage-bar")!;
  expect(Array.from(bar.children, (el) => (el as HTMLElement).style.flexGrow)).toEqual(["600", "37400000", "300"]);
  expect(screen.getByText("37.4M").title).toBe("37,400,000");
  expect(screen.getByText(/incl\. 150 reasoning/i)).toBeTruthy();
  expect(screen.queryByText("Cache write")).toBeNull();
});

it.each([0, 44000])("counts cache-only telemetry (%i) toward the normative total", cacheReadTokens => {
  const usage = { inputTokens: null, outputTokens: null, reasoningTokens: null, cacheReadTokens, cacheWriteTokens: null };
  const task = makeTaskRecord("cache", { rounds: emptyRoundStats({ usage }) });
  const { container } = render(<><RunTelemetry task={task} onCopyText={copy} /><dl><RoundUsage usage={usage} /></dl></>);
  expect(container.querySelector(".round-usage-total")?.textContent).toBe(cacheReadTokens ? "44K tok" : "0 tok");
});
