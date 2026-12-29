// @vitest-environment node

import { afterEach, expect, it, vi } from "vitest";
import {
  formatCompactDateTime, formatDuration, formatDurationMs, formatRelativeTime, formatRoundCounts, formatRoundStepCounts, formatTimestamp,
} from "./format";

afterEach(() => vi.useRealTimers());

it("distinguishes absent or non-finite time from the Unix epoch", () => {
  for (const value of [null, undefined, NaN, Infinity, -Infinity]) {
    expect(formatRelativeTime(value, 0)).toBe("—");
    expect(formatTimestamp(value)).toBe("—");
    expect(formatDurationMs(value)).toBeNull();
    expect(formatDuration(0, value)).toBe("—");
    expect(formatDuration(value, 0)).toBe("—");
  }
  expect(formatRelativeTime(0, 0)).toBe("just now");
  expect(formatTimestamp(Number.MAX_SAFE_INTEGER)).toBe("—");
  expect(formatCompactDateTime(Number.MAX_SAFE_INTEGER)).toBe("Unknown time");
});

it("switches relative units at the same boundaries in both directions", () => {
  for (const [ms, unit] of [
    [5_000, "5s"], [59_999, "59s"], [60_000, "1m"], [3_599_999, "59m"],
    [3_600_000, "1h"], [86_399_999, "23h"], [86_400_000, "1d"],
  ] as const) {
    expect(formatRelativeTime(0, ms)).toBe(`${unit} ago`);
    expect(formatRelativeTime(ms, 0)).toBe(`in ${unit}`);
  }
  expect(formatRelativeTime(4_999, 0)).toBe("just now");
  expect(formatRelativeTime(0, 4_999)).toBe("just now");
});

it("uses local calendar boundaries rather than a rolling 24-hour window", () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2024, 2, 1, 0, 1));
  const leapDay = new Date(2024, 1, 29, 23, 59, 5).getTime();
  expect(formatTimestamp(leapDay)).toBe("2024-02-29 23:59:05");
  expect(formatCompactDateTime(leapDay)).toBe("02-29 23:59");
  expect(formatCompactDateTime(Date.now(), "second")).toBe("00:01:00");
  expect(formatCompactDateTime(new Date(2023, 11, 31, 12).getTime())).toBe("2023-12-31 12:00");
});

it("keeps invalid reported durations distinct from clamped run intervals", () => {
  expect(formatDurationMs(-1)).toBeNull();
  expect(formatDuration(10, 9)).toBe("0s");
  expect(formatDurationMs(0)).toBe("0ms");
  expect(formatDurationMs(1_000)).toBe("1.0s");
  expect(formatDuration(0, 59_500)).toBe("1m");
  expect(formatDurationMs(119_500)).toBe("1m 60s");
  expect(formatDuration(0, 119_500)).toBe("2m");
  expect(formatDurationMs(90_060_000)).toBe("25h 1m");
  expect(formatDuration(0, 90_060_000)).toBe("25h 1m");
});

it("formats grouped step counts and distinguishes missing reports", () => {
  expect(formatRoundStepCounts(null)).toBe("—");
  expect(formatRoundCounts(0, 0)).toBe("—");
  expect(formatRoundCounts(2_000, 1_200)).toBe("1,200/2,000");
});
