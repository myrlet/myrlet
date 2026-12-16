// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { makeWorker } from "../../test/fixtures";
import { WorkerMetricsSection } from "./WorkerMetricsSection";

afterEach(cleanup);

const SAMPLE = {
  sampleSeq: 42,
  sampledAtMs: Date.now() - 15_000,
  acceptedAtMs: Date.now() - 14_500,
  intervalMs: 10_000,
  scope: "container" as const,
  cpu: { usageCores: 1.25, capacityCores: 2.0 },
  memory: { usedBytes: 1073741824, capacityBytes: 4294967296 },
  disk: {
    totalBytes: 107374182400,
    availableBytes: 53687091200,
    readBytesPerSecond: 0,
    writeBytesPerSecond: null,
  },
};

describe("WorkerMetricsSection", () => {
  it("renders the latest heartbeat sample with scope, measured zero, and unknown null", () => {
    const worker = makeWorker("worker-1", {
      online: true,
      metrics: { latest: SAMPLE, freshness: "fresh" },
    });
    render(<WorkerMetricsSection worker={worker} online />);

    expect(screen.getByText("Container")).toBeTruthy();
    expect(screen.getByText("1.25c / 2c (63%)")).toBeTruthy();
    expect(screen.getByText("1 GiB / 4 GiB (25%)")).toBeTruthy();
    expect(screen.getByText("50 GiB free")).toBeTruthy();
    expect(screen.getByText("50 GiB / 100 GiB (50%)")).toBeTruthy();
    expect(screen.getByText("Read 0 B/s")).toBeTruthy();
    expect(screen.getByText("Write —")).toBeTruthy();
    // The history query and sparkline charts were removed.
    expect(screen.queryByRole("slider", { name: "CPU usage trend" })).toBeNull();
    expect(screen.queryByRole("button", { name: "6h" })).toBeNull();
  });

  it("shows neverReported wording when no heartbeat sample has arrived", () => {
    const worker = makeWorker("worker-empty", {
      metrics: { latest: null, freshness: "neverReported" },
    });
    render(<WorkerMetricsSection worker={worker} online />);
    expect(screen.getByText("No recent samples")).toBeTruthy();
    expect(screen.getByText(/next heartbeat/)).toBeTruthy();
  });

  it("labels stale offline text honestly", () => {
    const worker = makeWorker("worker-offline", {
      online: false,
      metrics: { latest: SAMPLE, freshness: "stale" },
    });
    render(<WorkerMetricsSection worker={worker} online={false} />);
    expect(screen.getByText("Stale")).toBeTruthy();
    expect(screen.getByText(/Worker offline · showing the last sample/)).toBeTruthy();
  });
});
