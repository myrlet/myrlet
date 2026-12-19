// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { WorkerSamples } from "../../state/WorkerSamples";
import { diskWarning } from "../../model/workerMetrics";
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
    expect(screen.getByText("1.25c").parentElement?.textContent).toBe("1.25c / 2c");
    expect(screen.getByText("63%")).toBeTruthy();
    expect(screen.getByText("1 GiB").parentElement?.textContent).toBe("1 GiB / 4 GiB");
    expect(screen.getByText("50 GiB free")).toBeTruthy();
    expect(screen.getByText("50 GiB").parentElement?.textContent).toBe("50 GiB / 100 GiB");
    expect(screen.getByText("Read 0 B/s")).toBeTruthy();
    expect(screen.queryByText(/Write/)).toBeNull();
    expect(screen.queryByRole("slider")).toBeNull();
  });

  it("replaces the reading on refresh and drops it after a disconnect", () => {
    const worker = makeWorker("offline", { metrics: { latest: SAMPLE, freshness: "stale" } });
    const view = render(<WorkerMetricsSection worker={worker} online />);
    expect(screen.getByText("Stale")).toBeTruthy();
    view.rerender(<WorkerMetricsSection worker={worker} online={false} />);
    expect(screen.getByText("Unavailable while offline")).toBeTruthy();
    expect(screen.queryByText("1.25c")).toBeNull();
    view.rerender(<WorkerMetricsSection worker={makeWorker("new")} online />);
    expect(screen.getByText("No sample yet")).toBeTruthy();
    expect(screen.queryByText("CPU")).toBeNull();
  });

  it("shows partial readings without inventing usage, capacity or rates", () => {
    const latest = { ...SAMPLE, cpu: { usageCores: 0, capacityCores: null },
      memory: { usedBytes: null, capacityBytes: 1024 },
      disk: { totalBytes: null, availableBytes: 0, readBytesPerSecond: null, writeBytesPerSecond: null } };
    const worker = makeWorker("partial", { metrics: { latest, freshness: "fresh" } });
    const { container } = render(<WorkerMetricsSection worker={worker} online />);
    expect(screen.getByText("0c")).toBeTruthy();
    expect(screen.getByText("1 KiB capacity")).toBeTruthy();
    expect(screen.getByText("0 B free")).toBeTruthy();
    expect(container.querySelector(".worker-metric-bar, .worker-metric-io")).toBeNull();
  });

  it("distinguishes a sample without measurements from disk throughput alone", () => {
    const latest = { ...SAMPLE, cpu: { usageCores: null, capacityCores: null },
      memory: { usedBytes: null, capacityBytes: null },
      disk: { totalBytes: null, availableBytes: null, readBytesPerSecond: null, writeBytesPerSecond: null } };
    const worker = makeWorker("empty", { metrics: { latest, freshness: "fresh" } });
    const view = render(<WorkerMetricsSection worker={worker} online />);
    expect(screen.getByText("No measurements reported")).toBeTruthy();
    const next = { ...latest, disk: { ...latest.disk, writeBytesPerSecond: 0 } };
    view.rerender(<WorkerMetricsSection worker={{ ...worker, metrics: { latest: next, freshness: "fresh" } }} online />);
    expect(screen.queryByText("No measurements reported")).toBeNull();
    expect(screen.getByText("Disk I/O")).toBeTruthy();
    expect(screen.getByText("Write 0 B/s")).toBeTruthy();
  });
});

it("plots distinct samples only, drops history on reset, and omits a memory gauge without capacity", () => {
  const session = {};
  function panel(seq: number) {
    const latest = { ...SAMPLE, sampleSeq: seq, sampledAtMs: seq * 1000, memory: { ...SAMPLE.memory, capacityBytes: null } };
    const worker = makeWorker("dev", { online: true, metrics: { latest, freshness: "fresh" } });
    return <WorkerSamples workers={[worker]} session={session}><WorkerMetricsSection worker={worker} online /></WorkerSamples>;
  }
  const view = render(panel(1));
  view.rerender(panel(1));
  expect(view.container.querySelectorAll("polyline")).toHaveLength(0);
  expect(screen.getByText("1 GiB").parentElement?.textContent).toBe("1 GiB used");
  expect(view.container.querySelectorAll(".worker-metric-bar")).toHaveLength(2);
  view.rerender(panel(2));
  expect(view.container.querySelectorAll("polyline")).toHaveLength(3);
  view.rerender(panel(1));
  expect(view.container.querySelectorAll("polyline")).toHaveLength(0);
  expect([35, 34, 20, 19, null].map(availableBytes => diskWarning({ ...SAMPLE.disk, totalBytes: 100, availableBytes })))
    .toEqual([undefined, "warning", "warning", "critical", undefined]);
});
