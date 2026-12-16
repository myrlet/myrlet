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
    expect(screen.getByText("50 GiB free")).toBeTruthy();
    expect(screen.getByText("50 GiB / 100 GiB (50%)")).toBeTruthy();
    expect(screen.getByText("Read 0 B/s")).toBeTruthy();
    expect(screen.getByText("Write —")).toBeTruthy();

    await waitFor(() => expect(fetcher).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("slider", { name: "CPU usage trend" })).toBeTruthy();
    expect(screen.getByRole("slider", { name: "Memory usage trend" })).toBeTruthy();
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

type HistoryResponse = import("../../api/types").WorkerMetricsHistoryResponse;
type SampleRecord = import("../../api/types").WorkerMetricSampleRecord;

function history(workerId: string, samples: SampleRecord[]): HistoryResponse {
  return { workerId, fromMs: 0, toMs: Date.now(), samples, nextAfterSeq: null };
}

describe("WorkerMetricsSection live refresh", () => {
  it("reloads history in the background on a refresh revision and coalesces a burst into one rerun", async () => {
    const worker = makeWorker("refresh", { online: true, metrics: { latest: SAMPLE, freshness: "fresh" } });
    const older = { ...SAMPLE, sampleSeq: 41, sampledAtMs: SAMPLE.sampledAtMs - 10_000 };
    const fetcher = vi.fn().mockResolvedValue(history("refresh", [older, SAMPLE]));
    const props = { worker, online: true, onFetchMetricsHistory: fetcher };
    const view = render(<WorkerMetricsSection {...props} refreshRevision={0} />);
    await screen.findByRole("slider", { name: "CPU usage trend" });
    expect(fetcher).toHaveBeenCalledTimes(1);

    let finish!: (response: HistoryResponse) => void;
    fetcher.mockImplementationOnce(() => new Promise<HistoryResponse>((done) => (finish = done)));
    // The live stream reopened: sampleSeq is unchanged, history is read again.
    view.rerender(<WorkerMetricsSection {...props} refreshRevision={1} />);
    expect(fetcher).toHaveBeenCalledTimes(2);
    expect(fetcher.mock.calls[1]![1].afterSeq).toBeUndefined();
    // Background refresh keeps the last-known chart instead of flashing placeholders.
    expect(view.container.querySelectorAll(".trend-skeleton")).toHaveLength(0);
    expect(screen.getByRole("slider", { name: "CPU usage trend" })).toBeTruthy();

    view.rerender(<WorkerMetricsSection {...props} refreshRevision={2} />);
    view.rerender(<WorkerMetricsSection {...props} refreshRevision={3} />);
    expect(fetcher).toHaveBeenCalledTimes(2);
    finish(history("refresh", [older, SAMPLE]));
    await waitFor(() => expect(fetcher).toHaveBeenCalledTimes(3));
    await Promise.resolve();
    expect(fetcher).toHaveBeenCalledTimes(3);
  });

  it("keeps last-known samples and states a failed background refresh", async () => {
    const worker = makeWorker("refresh-fail", { metrics: { latest: SAMPLE, freshness: "fresh" } });
    const fetcher = vi
      .fn()
      .mockResolvedValueOnce(history("refresh-fail", [SAMPLE]))
      .mockRejectedValueOnce(new Error("Hub history temporarily unavailable"));
    const props = { worker, online: true, onFetchMetricsHistory: fetcher };
    const view = render(<WorkerMetricsSection {...props} refreshRevision={4} />);
    await screen.findByRole("img", { name: "CPU usage trend" });

    view.rerender(<WorkerMetricsSection {...props} refreshRevision={5} />);
    expect(await screen.findByText("Hub history temporarily unavailable")).toBeTruthy();
    expect(screen.getByRole("img", { name: "CPU usage trend" })).toBeTruthy();
  });

  it("appends after the loaded cursor when the Snapshot carries a newer sample", async () => {
    const worker = makeWorker("append", { metrics: { latest: SAMPLE, freshness: "fresh" } });
    const newer = { ...SAMPLE, sampleSeq: 43, sampledAtMs: SAMPLE.sampledAtMs + 10_000 };
    const fetcher = vi
      .fn()
      .mockResolvedValueOnce(history("append", [SAMPLE]))
      .mockResolvedValueOnce(history("append", [newer]));
    const view = render(<WorkerMetricsSection worker={worker} online onFetchMetricsHistory={fetcher} />);
    await screen.findByRole("img", { name: "CPU usage trend" });

    const next = makeWorker("append", { metrics: { latest: newer, freshness: "fresh" } });
    view.rerender(<WorkerMetricsSection worker={next} online onFetchMetricsHistory={fetcher} />);
    await waitFor(() => expect(fetcher).toHaveBeenCalledTimes(2));
    expect(fetcher.mock.calls[1]![1].afterSeq).toBe(42);
  });

  it("draws a reporting gap as a break, not a connecting slope", async () => {
    const base = Date.now() - 20 * 60_000;
    const at = (seq: number, offsetMs: number) => ({ ...SAMPLE, sampleSeq: seq, sampledAtMs: base + offsetMs });
    const samples = [at(1, 0), at(2, 10_000), at(3, 5 * 60_000)];
    const worker = makeWorker("gap", { metrics: { latest: samples[2]!, freshness: "fresh" } });
    const fetcher = vi.fn().mockResolvedValue(history("gap", samples));
    render(<WorkerMetricsSection worker={worker} online onFetchMetricsHistory={fetcher} />);

    const cpu = await screen.findByRole("slider", {
      name: "CPU usage trend, with gaps where no samples were reported",
    });
    // One stroke for the first two samples and an isolated point after the gap.
    expect(cpu.querySelectorAll("path")).toHaveLength(1);
    expect(cpu.querySelectorAll("circle")).toHaveLength(1);
  });
});

it("retains the full time domain and synchronizes keyboard inspection between charts", async () => {
  const worker = makeWorker("keys", { metrics: { latest: SAMPLE, freshness: "fresh" } });
  const older = { ...SAMPLE, sampleSeq: 41, sampledAtMs: SAMPLE.sampledAtMs - 10_000 };
  const fetcher = vi.fn().mockResolvedValue(history("keys", [older, SAMPLE]));
  const { container } = render(<WorkerMetricsSection worker={worker} online onFetchMetricsHistory={fetcher} />);
  const cpu = await screen.findByRole("slider", { name: "CPU usage trend" });
  const memory = screen.getByRole("slider", { name: "Memory usage trend" });
  fireEvent.keyDown(cpu, { key: "Home" });
  expect(cpu.getAttribute("aria-valuenow")).toBe("1");
  expect(memory.getAttribute("aria-valuenow")).toBe("1");
  const cursors = container.querySelectorAll(".worker-sparkline-cursor");
  expect(cursors).toHaveLength(3);
  // Both samples are near the end, so the first must not be drawn an hour ago.
  expect(Number(cursors[0].getAttribute("x1"))).toBeGreaterThan(220);
  fireEvent.blur(cpu, { relatedTarget: memory });
  expect(memory.getAttribute("aria-valuenow")).toBe("1");
  fireEvent.keyDown(memory, { key: "ArrowRight" });
  expect(cpu.getAttribute("aria-valuenow")).toBe("2");
  fireEvent.blur(memory);
  expect(container.querySelectorAll(".worker-sparkline-cursor")).toHaveLength(0);
});
