// @vitest-environment node

import { describe, expect, it } from "vitest";

import {
  diskUsedBytes,
  formatBytes,
  formatBytesPerSecond,
  formatCores,
  metricScopeLabel,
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

  it("distinguishes measurement boundaries", () => {
    expect(metricScopeLabel("container")).toBe("Container");
    expect(metricScopeLabel("host")).toBe("Host");
    expect(metricScopeLabel("vm")).toBe("VM");
  });
});
