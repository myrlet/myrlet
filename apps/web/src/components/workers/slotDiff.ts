import type { SlotInventory } from "../../api/types";
import { CAPABILITY_STATE_LABELS } from "../../format";
import { harnessName } from "./WorkerInventory";

interface Item {
  name: string;
  value?: string;
}

interface FieldChange {
  kind: "Added" | "Removed" | "Changed";
  name: string;
  before?: string;
  after?: string;
}

/** Match equal entries first, then pair remaining entries by identity for state changes. */
function compareItems(applied: Item[], reported: Item[]): FieldChange[] {
  const remaining = [...applied];
  const edited = reported.filter((item) => {
    const index = remaining.findIndex((old) => old.name === item.name && old.value === item.value);
    if (index < 0) return true;
    remaining.splice(index, 1);
    return false;
  });
  const changes: FieldChange[] = edited.map((item) => {
    const index = remaining.findIndex((old) => old.name === item.name);
    if (index < 0) return { kind: "Added", name: item.name, after: item.value };
    const [old] = remaining.splice(index, 1);
    return { kind: "Changed", name: item.name, before: old.value, after: item.value };
  });
  for (const item of remaining) changes.push({ kind: "Removed", name: item.name, before: item.value });
  return changes;
}

function slotFields(slot: SlotInventory | undefined) {
  return {
    Status: slot ? [{ name: "", value: slot.enabled ? "Enabled" : "Disabled" }] : [],
    Harnesses: slot?.executors.map(({ id, kind }) => ({ name: id, value: harnessName(kind) })) ?? [],
    Capabilities: slot?.capabilities.map(({ name, state }) => ({ name, value: CAPABILITY_STATE_LABELS[state] })) ?? [],
    Roles: slot?.roles.map((name) => ({ name })) ?? [],
    "Advisory capacity": slot ? [{ name: "", value: slot.advisoryCapacity?.toString() ?? "Unknown" }] : [],
  };
}

export function slotDiff(applied: SlotInventory | undefined, reported: SlotInventory | undefined) {
  const before = slotFields(applied);
  const after = slotFields(reported);
  const fields: { label: string; items: FieldChange[] }[] = [];
  for (const label of Object.keys(before) as (keyof typeof before)[]) {
    const items = compareItems(before[label], after[label]);
    if (items.length) fields.push({ label, items });
  }
  if (applied && reported) {
    const oldIds = applied.executors.map(({ id }) => id);
    const newIds = reported.executors.map(({ id }) => id);
    // The first executor is the default. Also retain relative-order changes below it.
    if (oldIds.length && newIds.length && oldIds[0] !== newIds[0]) {
      fields.push({ label: "Default Harness", items: [{ kind: "Changed", name: "", before: oldIds[0], after: newIds[0] }] });
    }
    const oldOrder = oldIds.filter((id) => newIds.includes(id));
    const newOrder = newIds.filter((id) => oldIds.includes(id));
    if (oldOrder.some((id, index) => id !== newOrder[index])) {
      fields.push({ label: "Harness order", items: [{ kind: "Changed", name: "", before: oldOrder.join(" → "), after: newOrder.join(" → ") }] });
    }
  }
  return { kind: !applied ? "Added" : !reported ? "Removed" : "Changed", fields };
}
