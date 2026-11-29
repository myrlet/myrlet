import type { SlotInventory } from "../../api/types";

/** A label is shown once per Worker. Keep its Slot claims to detect edits on review. */
export function workerCapabilities(slots: readonly SlotInventory[]) {
  const claims = new Map<string, string[]>();
  for (const slot of slots) {
    for (const { name, state } of slot.capabilities) {
      const claim = JSON.stringify([slot.slotId, state]);
      const entries = claims.get(name);
      if (entries) entries.push(claim);
      else claims.set(name, [claim]);
    }
  }
  for (const entries of claims.values()) entries.sort();
  return claims;
}

export function capabilityChanges(applied: readonly SlotInventory[], reported: readonly SlotInventory[]) {
  const before = workerCapabilities(applied);
  const after = workerCapabilities(reported);
  const changes: { name: string; kind: "Added" | "Removed" | "Modified" }[] = [];
  for (const name of [...new Set([...after.keys(), ...before.keys()])].sort()) {
    const previous = before.get(name);
    const current = after.get(name);
    if (!previous) changes.push({ name, kind: "Added" });
    else if (!current) changes.push({ name, kind: "Removed" });
    else if (previous.length !== current.length || current.some((entry, i) => entry !== previous[i])) {
      changes.push({ name, kind: "Modified" });
    }
  }
  return changes;
}
