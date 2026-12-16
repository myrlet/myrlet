import { describe, expect, it } from "vitest";

import {
  compactWorkerMetricsSummary,
  diskUsedBytes,
  formatBytes,
  formatBytesPerSecond,
  formatCores,
  metricScopeLabel,
  metricsFreshnessLabel,
  metricSampleGaps,
  ratioPercent,
} from "./workerMetrics";

describe("workerMetrics formatters", () => {
  it("distinguishes null unknown from measured zero", () => {
    expect(formatCores(null)).toBe("—");
    expect(formatCores(0)).toBe("0c");
    expect(formatCores(1.25)).toBe("1.25c");

    expect(formatBytes(null)).toBe("—");
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1024 * 1024 * 1024)).toBe("1 GiB");

    expect(formatBytesPerSecond(null)).toBe("—");
    expect(formatBytesPerSecond(0)).toBe("0 B/s");
    expect(formatBytesPerSecond(1024 * 100)).toBe("100 KiB/s");
  });

  it("never invents percentages when capacity is missing or zero", () => {
    expect(ratioPercent(1, null)).toBeNull();
    expect(ratioPercent(null, 4)).toBeNull();
    expect(ratioPercent(1, 0)).toBeNull();
    expect(ratioPercent(0, 4)).toBe(0);
    expect(ratioPercent(1.25, 2)).toBe(63);
  });

  it("derives disk used bytes only when both bounds exist", () => {
    expect(
      diskUsedBytes({
        totalBytes: 100,
        availableBytes: 40,
        readBytesPerSecond: null,
        writeBytesPerSecond: null,
      }),
    ).toBe(60);
    expect(
      diskUsedBytes({
        totalBytes: null,
        availableBytes: 40,
        readBytesPerSecond: null,
        writeBytesPerSecond: null,
      }),
    ).toBeNull();
  });

  it("uses retention-relative freshness wording and explicit scope labels", () => {
    expect(metricsFreshnessLabel("neverReported")).toBe("No recent samples");
    expect(metricsFreshnessLabel("stale")).toBe("Stale");
    expect(metricScopeLabel("container")).toBe("Container");
  });

  it("builds a compact summary for Worker rows without hiding stale status", () => {
    const summary = compactWorkerMetricsSummary({
      freshness: "stale",
      latest: {
        sampleSeq: 42,
        sampledAtMs: 1_796_730_000_000,
        acceptedAtMs: 1_796_730_000_500,
        intervalMs: 10_000,
        scope: "container",
        cpu: { usageCores: 1.25, capacityCores: 2 },
        memory: { usedBytes: 1073741824, capacityBytes: 4294967296 },
        disk: {
          totalBytes: 107374182400,
          availableBytes: 53687091200,
          readBytesPerSecond: 102400,
          writeBytesPerSecond: 204800,
        },
      },
    });
    expect(summary.hasAny).toBe(true);
    expect(summary.stale).toBe(true);
    expect(summary.cpuText).toBe("1.25c/2c");
    expect(summary.memText).toBe("1 GiB/4 GiB");
    expect(summary.diskFreeText).toBe("50 GiB free");
  });

  it("marks a gap where best-effort samples were not reported, never across normal cadence", () => {
    const at = (seconds: number) => ({ sampledAtMs: 1_796_730_000_000 + seconds * 1000 });
    // 10 s cadence, two dropped ticks (30 s), then a Worker offline for five minutes.
    expect(metricSampleGaps([at(0), at(10), at(40), at(340), at(350)])).toEqual([false, false, false, true, false]);
    expect(metricSampleGaps([])).toEqual([]);
    expect(metricSampleGaps([at(0)])).toEqual([false]);
  });
});

it("breaks charts across execution boundaries and clock rollbacks", () => {
  expect(metricSampleGaps([
    { sampledAtMs: 1000, scope: "host" },
    { sampledAtMs: 2000, scope: "container" },
    { sampledAtMs: 1500, scope: "container" },
    { sampledAtMs: 2500, scope: "container" },
  ])).toEqual([false, true, true, false]);
});
