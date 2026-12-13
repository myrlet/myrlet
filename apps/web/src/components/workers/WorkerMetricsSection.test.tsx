// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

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

describe("WorkerMetricsSection (#232)", () => {
  it("renders fresh resource readouts, explicit scope, measured zero vs unknown null, and SVG trends", async () => {
    const worker = makeWorker("worker-1", {
      online: true,
      metrics: { latest: SAMPLE, freshness: "fresh" },
    });
    const fetcher = vi.fn().mockResolvedValue({
      workerId: "worker-1",
      fromMs: SAMPLE.sampledAtMs - 60_000,
      toMs: SAMPLE.sampledAtMs,
      samples: [{ ...SAMPLE, sampleSeq: 41, sampledAtMs: SAMPLE.sampledAtMs - 10_000 }, SAMPLE],
      nextAfterSeq: null,
    });

    render(<WorkerMetricsSection worker={worker} online onFetchMetricsHistory={fetcher} />);

    expect(screen.getByText("Container")).toBeTruthy();
    expect(screen.getByText("1.25c / 2c (63%)")).toBeTruthy();
    expect(screen.getByText("1 GiB / 4 GiB (25%)")).toBeTruthy();
    expect(screen.getByText("50 GiB free / 100 GiB")).toBeTruthy();
    expect(screen.getByText("R 0 B/s")).toBeTruthy();
    expect(screen.getByText("W —")).toBeTruthy();

    await waitFor(() => expect(fetcher).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("img", { name: "CPU usage trend" })).toBeTruthy();
    expect(screen.getByRole("img", { name: "Memory usage trend" })).toBeTruthy();
  });

  it("shows retention-relative empty wording when neverReported", () => {
    const worker = makeWorker("worker-empty", {
      metrics: { latest: null, freshness: "neverReported" },
    });

    render(<WorkerMetricsSection worker={worker} online />);

    expect(screen.getByText("No recent samples")).toBeTruthy();
    expect(screen.getByText(/No recent resource samples in the Hub retention window/)).toBeTruthy();
  });

  it("labels stale offline history honestly and supports retrying failed history reads", async () => {
    const worker = makeWorker("worker-offline", {
      online: false,
      metrics: { latest: SAMPLE, freshness: "stale" },
    });
    const fetcher = vi
      .fn()
      .mockRejectedValueOnce(new Error("Hub history temporarily unavailable"))
      .mockResolvedValueOnce({
        workerId: "worker-offline",
        fromMs: SAMPLE.sampledAtMs - 60_000,
        toMs: SAMPLE.sampledAtMs,
        samples: [SAMPLE],
        nextAfterSeq: null,
      });

    render(<WorkerMetricsSection worker={worker} online={false} onFetchMetricsHistory={fetcher} />);

    expect(screen.getByText("Stale")).toBeTruthy();
    expect(screen.getByText(/Worker offline · showing retained history/)).toBeTruthy();

    await waitFor(() => expect(screen.getByText("Hub history temporarily unavailable")).toBeTruthy());

    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(fetcher).toHaveBeenCalledTimes(2));
    expect(screen.getByRole("img", { name: "CPU usage trend" })).toBeTruthy();
  });
});

it("renders three loading placeholders until a time range resolves to empty", async () => {
  const worker = makeWorker("trend", { metrics: { latest: SAMPLE, freshness: "fresh" } });
  let resolve!: () => void;
  const fetcher = vi.fn(
    () =>
      new Promise<import("../../api/types").WorkerMetricsHistoryResponse>((done) => {
        resolve = () => done({ workerId: "trend", fromMs: 0, toMs: 1, samples: [], nextAfterSeq: null });
      }),
  );
  const view = render(<WorkerMetricsSection worker={worker} online onFetchMetricsHistory={fetcher} />);
  expect(view.container.querySelectorAll(".trend-skeleton")).toHaveLength(3);
  expect(screen.queryByText(/No samples recorded/)).toBeNull();
  resolve();
  expect(await screen.findByText("No samples recorded in the last 1h.")).toBeTruthy();
  fireEvent.click(screen.getByText("6h"));
  expect(view.container.querySelectorAll(".trend-skeleton")).toHaveLength(3);
  expect(screen.queryByText(/No samples recorded/)).toBeNull();
  resolve();
  expect(await screen.findByText("No samples recorded in the last 6h.")).toBeTruthy();
});
