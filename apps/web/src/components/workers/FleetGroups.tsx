import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ChevronDown, ChevronRight, Search } from "lucide-react";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { workerLabel } from "../../model/workerPresence";
import { DropdownMenu, MenuItem } from "../../shared/ui/DropdownMenu";
import { WORKER_FILTERS, workerState } from "./workerFilters";

type Group = { worker: WorkerRecord; claims: SnapshotTaskSummary[] };

/** Fold only the rows. The plot still describes the entire loaded fleet. */
export function FleetGroups({ groups, selectedTaskId, children }: {
  groups: readonly Group[]; selectedTaskId?: string | null; children: (group: Group) => ReactNode;
}) {
  const [folded, setFolded] = useState(new Set<string>());
  const [target, setTarget] = useState<string>();
  const root = useRef<HTMLDivElement>(null);
  const owner = selectedTaskId && groups.find(g => g.claims.some(t => t.id === selectedTaskId))?.worker;
  const state = owner ? workerState(owner) : null;
  useLayoutEffect(() => {
    if (!state) return;
    setFolded(previous => {
      if (!previous.has(state)) return previous;
      const next = new Set(previous);
      next.delete(state);
      return next;
    });
  }, [state, selectedTaskId]);
  useLayoutEffect(() => {
    if (!target) return;
    const row = Array.from(root.current?.querySelectorAll<HTMLElement>("[data-fleet-id]") ?? [])
      .find(node => node.dataset.fleetId === target);
    row?.querySelector<HTMLButtonElement>(".worker-lane-header")?.focus({ preventScroll: true });
    row?.scrollIntoView?.({ block: "center" });
    setTarget(undefined);
  }, [target]);
  if (groups.length < 10) return <>{groups.map(children)}</>;
  return <div className="fleet-groups" ref={root}>
    <DropdownMenu label="Jump to Worker" align="start" className="fleet-jump-menu" trigger={
      <button className="fleet-jump" type="button"><Search size={14} />Jump to Worker · {groups.length}</button>
    }>
      {groups.map(({ worker }) => <MenuItem key={worker.workerId} onClick={() => {
        const next = new Set(folded);
        next.delete(workerState(worker));
        setFolded(next);
        setTarget(worker.workerId);
      }}>{workerLabel(worker)} · {worker.workerId.slice(-5)}</MenuItem>)}
    </DropdownMenu>
    {WORKER_FILTERS.map(({ value, label }) => {
      const rows = groups.filter(g => workerState(g.worker) === value);
      if (!rows.length) return null;
      const hidden = folded.has(value);
      const Icon = hidden ? ChevronRight : ChevronDown;
      return <div key={value}>
        <button type="button" className="fleet-fold" aria-expanded={!hidden} onClick={() => {
          const next = new Set(folded);
          if (hidden) next.delete(value); else next.add(value);
          setFolded(next);
        }}><Icon size={14} />{label} · {rows.length}</button>
        {!hidden && rows.map(children)}
      </div>;
    })}
  </div>;
}
