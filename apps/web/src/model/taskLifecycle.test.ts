// @vitest-environment node

/**
 * Lifecycle presentation for the #302 states: Starting/Running/Idle/Closing,
 * stale vs current connectivity, protected claims, and unknown usage. Nothing
 * infers termination, completion, or a Round boundary from missing data.
 */

import { describe, expect, it } from "vitest";

import { emptyRoundStats, makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { selectTaskPresentation } from "../model/taskPresentation";
import { roundOutcomeLabel } from "../model/taskRounds";

describe("claimed lifecycle signals", () => {
  it("states Starting without claiming execution has begun", () => {
    const task = makeSnapshot("t_start", { status: "starting", claimedWorkerId: "w", workerOnline: true });
    const presentation = selectTaskPresentation(task);
    expect(presentation.signal.tone).toBe("progress");
    expect(presentation.signal.text).toBe("Claimed · starting");
    expect(presentation.signal.ariaText).toContain("execution has not begun");
  });

  it("shows Running with reported Round steps or an explicit no-steps state", () => {
    const running = makeSnapshot("t_run", {
      status: "running",
      claimedWorkerId: "w",
      workerOnline: true,
      rounds: emptyRoundStats({ current: 2, observed: 2, settled: 1, completedSteps: 3, knownSteps: 5 }),
    });
    const presentation = selectTaskPresentation(running);
    expect(presentation.signal.text).toBe("Running · 3/5 steps");
    expect(presentation.signal.tone).toBe("progress");
    expect(presentation.roundNumber).toBe(2);

    const noSteps = makeSnapshot("t_run_empty", { status: "running", claimedWorkerId: "w", workerOnline: true });
    expect(selectTaskPresentation(noSteps).signal.text).toBe("Running · no steps reported");
    expect(selectTaskPresentation(noSteps).signal.tone).toBe("missing-progress");
  });

  it("treats Idle as availability, and only actionable when control is confirmed on the current connection", () => {
    const base = {
      status: "idle" as const,
      claimedWorkerId: "w",
      rounds: emptyRoundStats({ current: 3, observed: 3, settled: 3 }),
    };
    const actionable = selectTaskPresentation(makeSnapshot("t_idle", { ...base, workerOnline: true, controlAvailable: true }));
    expect(actionable.signal.text).toBe("Idle · Round 3");
    expect(actionable.signal.tone).toBe("idle");

    const noControl = selectTaskPresentation(makeSnapshot("t_idle_nc", { ...base, workerOnline: true, controlAvailable: false }));
    expect(noControl.signal.text).toBe("Idle · Round 3 · control unavailable");
    expect(noControl.signal.tone).toBe("stale");

    // A stale Idle is never presented as an actionable handoff.
    const offline = selectTaskPresentation(makeSnapshot("t_idle_off", { ...base, workerOnline: false, controlAvailable: false }));
    expect(offline.signal.text).toBe("Idle · Round 3 · offline");
    expect(offline.signal.tone).toBe("stale");
  });

  it("keeps Closing as draining accepted work rather than terminated", () => {
    const task = makeSnapshot("t_close", { status: "closing", claimedWorkerId: "w", workerOnline: true });
    const presentation = selectTaskPresentation(task);
    expect(presentation.signal.text).toBe("Closing");
    expect(presentation.signal.tone).toBe("closing");
    expect(presentation.signal.ariaText).toContain("draining accepted work");
  });

  it("labels a protected claim on a cancelled Task instead of implying safe release", () => {
    const task = makeSnapshot("t_cancel_claim", {
      status: "cancelled",
      claimedWorkerId: "w",
      claimReleasedAtMs: null,
      cancelState: "uncertain",
      finishedAtMs: null,
    });
    const presentation = selectTaskPresentation(task);
    expect(presentation.signal.text).toContain("Claim protected until safe release");
    expect(presentation.signal.ariaText).toContain("Claim protected");
  });

  it("does not call a cancelled claim protected once it was released", () => {
    const task = makeSnapshot("t_cancel_released", {
      status: "cancelled",
      claimedWorkerId: "w",
      claimReleasedAtMs: 5_000,
      cancelState: "confirmed",
    });
    expect(selectTaskPresentation(task).signal.text).not.toContain("Claim protected");
  });

  it("reports a finished Task's settled Rounds and measured active time, not a verdict", () => {
    const task = makeSnapshot("t_done", {
      status: "finished",
      createdAtMs: 1_000,
      finishedAtMs: 61_000,
      rounds: emptyRoundStats({ observed: 2, settled: 2, completedSteps: 4, knownSteps: 4, activeMs: 30_000 }),
    });
    const presentation = selectTaskPresentation(task);
    expect(presentation.signal.text).toContain("2 rounds");
    expect(presentation.signal.text).toContain("4/4 steps");
    expect(presentation.signal.tone).toBe("finished");
  });
});

describe("round result and usage honesty", () => {
  it("keeps an open Round distinct from a settled one", () => {
    expect(roundOutcomeLabel(null, null)).toBe("Open");
    expect(roundOutcomeLabel("idle", 10)).toBe("Settled · Idle");
  });

  it("keeps unknown usage absent", () => {
    const record = makeTaskRecord("t_usage", { rounds: emptyRoundStats() });
    expect(record.rounds.usage).toBeNull();
  });
});
