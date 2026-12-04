import { describe, expect, it } from "vitest";

import type { ProgressStep } from "../../api/types";
import { planSegments, planSegmentWidths } from "./planSegments";

function step(overrides: Partial<ProgressStep> & Pick<ProgressStep, "index" | "status">): ProgressStep {
  return { title: `Step ${overrides.index}`, estimateMin: 1, ...overrides };
}

describe("reported plan segments", () => {
  it("uses reported elapsed time and an equal unit fallback for missing time", () => {
    const segments = planSegments([
      step({ index: 1, status: "done", startedAtMs: 0, endedAtMs: 100 }),
      step({ index: 2, status: "pending" }),
      step({ index: 3, status: "pending" }),
      step({ index: 4, status: "done", startedAtMs: 100, endedAtMs: 400 }),
    ]);

    expect(segments.map((segment) => segment.timed)).toEqual([true, false, false, true]);
    // Timed total is 400ms across four rows, so each untimed fallback is 100ms.
    expect(segments.map((segment) => segment.weight)).toEqual([100, 100, 100, 300]);
    expect(planSegmentWidths(segments).map((width) => Math.round(width * 10) / 10)).toEqual([
      16.7, 16.7, 16.7, 50,
    ]);
  });

  it("falls back to equal widths when no row has reported non-zero time", () => {
    const segments = planSegments([
      step({ index: 1, status: "done", startedAtMs: 0, endedAtMs: 0 }),
      step({ index: 2, status: "running", startedAtMs: 10 }),
      step({ index: 3, status: "pending" }),
    ]);

    expect(segments.map((segment) => segment.weight)).toEqual([1, 1, 1]);
    expect(planSegmentWidths(segments).map((width) => Math.round(width * 10) / 10)).toEqual([
      33.3, 33.3, 33.3,
    ]);
  });

  it("rejects reversed and non-finite timestamps", () => {
    const segments = planSegments([
      step({ index: 1, status: "done", startedAtMs: 20, endedAtMs: 10 }),
      step({ index: 2, status: "done", startedAtMs: Number.NaN, endedAtMs: 10 }),
    ]);

    expect(segments.map((segment) => segment.timed)).toEqual([false, false]);
    expect(planSegmentWidths(segments).reduce((sum, width) => sum + width, 0)).toBeCloseTo(100, 10);
  });

  it("keeps segment widths in source order and totals exactly 100", () => {
    const segments = planSegments([
      step({ index: 1, status: "pending" }),
      step({ index: 2, status: "done", startedAtMs: 0, endedAtMs: 1 }),
      step({ index: 3, status: "done", startedAtMs: 1, endedAtMs: 3 }),
    ]);
    const widths = planSegmentWidths(segments);

    expect(segments.map((segment) => segment.index)).toEqual([1, 2, 3]);
    expect(widths).toHaveLength(3);
    expect(widths.reduce((sum, width) => sum + width, 0)).toBeCloseTo(100, 10);
  });

  it("makes a long timed step visibly wider than a short timed step", () => {
    const segments = planSegments([
      step({ index: 1, status: "done", startedAtMs: 0, endedAtMs: 65_000 }),
      step({ index: 2, status: "done", startedAtMs: 65_000, endedAtMs: 70_000 }),
    ]);
    const widths = planSegmentWidths(segments);

    expect(widths[0]).toBeCloseTo(92.86, 2);
    expect(widths[1]).toBeCloseTo(7.14, 2);
    expect(widths[0]).toBeGreaterThan(widths[1] * 10);
  });
});
