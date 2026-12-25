import { DEPENDENCY_LABELS, taskStateMeta } from "../../format";
import type { InboxTaskSummary } from "../../api/types";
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

export function hiddenPendingBlockerCount(
  blockers: readonly { readonly id: string }[],
  shown: number,
  inboxSummaryByTask?: ReadonlyMap<string, InboxTaskSummary>,
): number {
  return blockers.slice(shown).filter(row => (inboxSummaryByTask?.get(row.id)?.pendingDecisionCount ?? 0) > 0).length;
}

export function hiddenPendingBlockerAria(count: number): string {
  return count === 1
    ? "1 hidden upstream task has pending decisions in Inbox"
    : `${count} hidden upstream tasks have pending decisions in Inbox`;
}

export function mixedPreview(
  model: TaskPresentation,
  limit: number,
  inboxSummaryByTask?: ReadonlyMap<string, InboxTaskSummary>,
): TaskPresentation {
  if (model.status !== "held" || model.blockers.length <= limit) return model;
  const blockers = sample(model.blockers, limit);
  const visible = blockers.slice(0, limit);
  const detail = visible.map(t => `${t.title} (${taskStateMeta(t.status).label})`).join(", ");
  const conditions = visible.map(t => DEPENDENCY_LABELS[t.condition]).join(", ");
  const hiddenPending = hiddenPendingBlockerCount(blockers, limit, inboxSummaryByTask);
  const hidden = hiddenPending > 0 ? ` · ${hiddenPendingBlockerAria(hiddenPending)}` : "";
  return {...model, blockers, signal: {...model.signal, ariaText: `${model.signal.text} · ${detail} · Requires ${conditions}${hidden}`}};
}
