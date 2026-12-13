/**
 * Round history facts: active vs elapsed time, state wording, and outcome labels.
 * Every rule reads the Hub's derived Round statistics; nothing infers a Round.
 */

import { describe, expect, it } from "vitest";

import { emptyRoundStats } from "../test/fixtures";
import {
  ascendingRounds,
  currentRound,
  formatActiveTime,
  formatElapsed,
  formatRoundTotals,
  roundOutcomeLabel,
  roundStateFacts,
} from "./taskRounds";

describe("Round totals and time", () => {
  it("reports settled/observed and active time from measured Rounds", () => {
    const rounds = emptyRoundStats({ observed: 3, settled: 2, activeMs: 125_000 });
    expect(formatRoundTotals(rounds)).toBe("2/3");
    expect(formatActiveTime(rounds)).toBe("2m 5s");
  });

  it("never reports an unknown total or active time as zero", () => {
    expect(formatRoundTotals(emptyRoundStats())).toBe("—");
    expect(formatActiveTime(emptyRoundStats())).toBe("—");
    expect(currentRound(emptyRoundStats())).toBeNull();
  });

  it("keeps wall-clock elapsed distinct from measured active time and labels it separately", () => {
    // Elapsed keeps growing while Idle; it must not be substituted for active time.
    expect(formatElapsed({ createdAtMs: 500, claimedAtMs: 1_000 }, "idle", 61_000)).toBe("1m");
    expect(formatElapsed({ createdAtMs: 500, claimedAtMs: 1_000 }, "running", 61_000)).toBe("1m");
    // Only a live claim has elapsed time; terminal and unclaimed states do not.
    expect(formatElapsed({ createdAtMs: 500, claimedAtMs: 1_000 }, "finished", 61_000)).toBeNull();
    expect(formatElapsed({ createdAtMs: 500, claimedAtMs: 1_000 }, "queued", 61_000)).toBeNull();
    expect(formatElapsed({ createdAtMs: 500, claimedAtMs: null }, "running", 61_000)).toBeNull();
  });
});

describe("round state facts", () => {
  const availability = { workerOnline: true, controlAvailable: true };

  it("names Idle as availability between Rounds, never completion", () => {
    const facts = roundStateFacts({ kind: "execution", status: "idle" }, { ...availability, roundNumber: 2 });
    expect(facts?.headline).toBe("Idle · Round 2");
    expect(facts?.detail).toContain("not completion");
  });

  it("flags Idle as not actionable when no usable control channel is confirmed", () => {
    const facts = roundStateFacts(
      { kind: "execution", status: "idle" },
      { workerOnline: true, controlAvailable: false, roundNumber: 1 },
    );
    expect(facts?.detail).toContain("control channel is not confirmed usable");
  });

  it("keeps a running Worker offline as last-observed, never as terminated", () => {
    const facts = roundStateFacts(
      { kind: "execution", status: "running" },
      { workerOnline: false, controlAvailable: null, roundNumber: 1 },
    );
    expect(facts?.detail).toContain("does not prove the execution stopped");
  });

  it("describes Closing as draining accepted work", () => {
    const facts = roundStateFacts({ kind: "execution", status: "closing" }, { ...availability, roundNumber: 3 });
    expect(facts?.headline).toBe("Closing · Round 3");
    expect(facts?.detail).toContain("drains");
  });

  it("says nothing for terminal, waiting, or coordination states", () => {
    for (const state of [
      { kind: "execution", status: "finished" },
      { kind: "execution", status: "cancelled" },
      { kind: "execution", status: "queued" },
      { kind: "coordination", status: "active" },
    ] as const) {
      expect(roundStateFacts(state, { ...availability, roundNumber: null })).toBeNull();
    }
  });
});

describe("round outcome labels", () => {
  it("labels every end reason and an open Round distinctly", () => {
    expect(roundOutcomeLabel(null, null)).toBe("Open");
    expect(roundOutcomeLabel("idle", 10)).toBe("Settled · Idle");
    expect(roundOutcomeLabel("closed", 10)).toBe("Settled · Closed");
    expect(roundOutcomeLabel("terminated", 10)).toBe("Settled · Terminated");
    expect(roundOutcomeLabel("cancelled", 10)).toBe("Settled · Cancelled");
    expect(roundOutcomeLabel("timeout", 10)).toBe("Settled · Timeout");
    // A missing end stamp is Open even if a reason leaked through.
    expect(roundOutcomeLabel("idle", null)).toBe("Open");
  });

  it("sorts a page ascending by Round number without dropping any", () => {
    const page = [{ number: 3 }, { number: 1 }, { number: 2 }].map((round) => ({
      ...emptyRoundStats(),
      ...round,
      taskId: "t",
      startedAtMs: 0,
      endedAtMs: null,
      reason: null,
      requestId: null,
      usage: null,
      hasResult: false,
    }));
    expect(ascendingRounds(page).map((round) => round.number)).toEqual([1, 2, 3]);
  });
});
