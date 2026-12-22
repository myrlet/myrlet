import { DEPENDENCY_LABELS, taskStateMeta } from "../../format";
import type { TaskPresentation } from "../../model/taskPresentation";


// Sample distinct states, then fill in original order. Never change the dependency graph.
export function sample<T extends { status?: string }>(rows: readonly T[], limit: number) {
  if (rows.length <= limit) return rows;
  const used = new Set<string | undefined>();
  const chosen = new Set<number>();
  rows.forEach((row, index) => {
    if (chosen.size < limit && !used.has(row.status)) {
      used.add(row.status);
      chosen.add(index);
    }
  });
  for (let i = 0; chosen.size < limit && i < rows.length; i++) chosen.add(i);
  return [...rows.filter((_, i) => chosen.has(i)), ...rows.filter((_, i) => !chosen.has(i))];
}

export function mixedPreview(model: TaskPresentation, limit: number): TaskPresentation {
  if (model.status !== "held" || model.blockers.length <= limit) return model;
  const blockers = sample(model.blockers, limit);
  const visible = blockers.slice(0, limit);
  const detail = visible.map(t => `${t.title} (${taskStateMeta(t).label})`).join(", ");
  const conditions = visible.map(t => DEPENDENCY_LABELS[t.condition]).join(", ");
  return {...model, blockers, signal: {...model.signal, ariaText: `${model.signal.text} · ${detail} · Requires ${conditions}`}};
}
