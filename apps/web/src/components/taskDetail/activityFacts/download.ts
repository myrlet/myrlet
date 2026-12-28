/** Filesystem-safe download names for a Task's raw stdout archive. */

function sanitizeFilenameSegment(value: string): string {
  const cleaned = value
    .trim()
    .replace(/[^a-zA-Z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return cleaned === "" ? "unknown" : cleaned;
}

/**
 * Deterministic, filesystem-safe download filename for a Task's raw stdout archive:
 * `myrlet-<workerId>-<taskId>-<harnessKind>-<UTC timestamp>.jsonl`.
 */
export function archiveDownloadFilename(
  task: { id: string; claimedWorkerId: string | null; run?: { executorKind: string } | null; executorKind?: string | null },
  nowMs = Date.now(),
): string {
  const workerId = sanitizeFilenameSegment(task.claimedWorkerId ?? "unclaimed");
  const taskId = sanitizeFilenameSegment(task.id);
  const harnessKind = sanitizeFilenameSegment(
    task.run?.executorKind ?? task.executorKind ?? "unknown",
  );
  const timestamp = new Date(nowMs)
    .toISOString()
    .replace(/[-:]/g, "")
    .replace(/\.\d{3}Z$/, "Z");
  return `myrlet-${workerId}-${taskId}-${harnessKind}-${timestamp}.jsonl`;
}
