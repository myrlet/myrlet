/**
 * Activity display time: which observation supplied a valid display instant.
 * Malformed values stay unknown and never fall back to wall time.
 */

import type { ActivityItem } from "../../../api/types";

export type ActivityTimeSource = "source" | "receipt";

/** One valid Activity display time and which observation supplied it. */
export interface ActivityDisplayTime {
  readonly ms: number;
  readonly source: ActivityTimeSource;
}

/** A valid Unix-millisecond instant for display; malformed values stay unknown. */
export function validActivityTimeMs(ms: number | null | undefined): ms is number {
  return typeof ms === "number" && Number.isSafeInteger(ms) && ms >= 0 && Number.isFinite(new Date(ms).getTime());
}

/** Prefer reliable native source time, then first Hub receipt time; otherwise unknown. */
export function activityDisplayTime(
  item: Pick<ActivityItem, "timestampMs" | "receivedAtMs">,
): ActivityDisplayTime | null {
  if (validActivityTimeMs(item.timestampMs)) return { ms: item.timestampMs, source: "source" };
  if (validActivityTimeMs(item.receivedAtMs)) return { ms: item.receivedAtMs, source: "receipt" };
  return null;
}

export function activityTimeSourceLabel(source: ActivityTimeSource | null): string {
  if (source === "source") return "Source time";
  if (source === "receipt") return "Hub receipt time";
  return "Sequence order";
}
