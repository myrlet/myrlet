/** Piecewise-constant concurrency of observed running intervals, with simultaneous events combined. */
export function concurrency(intervals: readonly { start: number; end: number; state: string }[], since: number, now: number) {
  const changes = new Map<number, number>();
  for (const row of intervals) {
    const start = Math.max(since, row.start);
    const end = Math.min(now, row.end);
    if (row.state !== "Running" || start >= end) continue;
    changes.set(start, (changes.get(start) ?? 0) + 1);
    if (end < now) changes.set(end, (changes.get(end) ?? 0) - 1);
  }
  let running = 0, peak = 0;
  const points = [...changes].sort(([a], [b]) => a - b).map(([time, change]) => {
    running += change;
    peak = Math.max(peak, running);
    return { time, running };
  });
  return { points, peak };
}
