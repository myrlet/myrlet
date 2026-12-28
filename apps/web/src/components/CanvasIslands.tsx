/**
 * Workspace chrome controls: the brand cluster, the Filter popover, and the
 * Settings menu.
 *
 * The Filter popover owns the All / Active & Blocked perspective, the status
 * multi-select, and the active Worker / lineage tokens. It is only mounted for
 * the Topology projection; By Worker has no status narrowing of its own.
 *
 * Every value is a Hub fact; nothing here infers health, progress, or a verdict.
 */

import { useRef } from "react";
import { Cpu, SlidersHorizontal, X } from "lucide-react";

import type { TaskStatus } from "../api/types";
import { formatCount } from "../format";
import type { TaskPerspective } from "../model/taskFilters";
import { Popover } from "../shared/ui/Popover";
import { BrandMark } from "./BrandMark";
import { StatusMenu } from "./StatusMenu";

export { RightIsland, type RightIslandProps } from "./workspace/SettingsMenu";

export function LeftIsland({ onReset }: { readonly onReset?: () => void } = {}) {
  const brand = <><BrandMark size={20} /><span className="brand-name">Myrlet</span></>;
  if (onReset) {
    return (
      <button
        type="button"
        className="app-bar-brand workspace-brand border-0 bg-transparent p-0 cursor-pointer"
        onClick={onReset}
        title="Return to Topology & clear filters"
      >
        {brand}
      </button>
    );
  }
  return <span className="app-bar-brand workspace-brand">{brand}</span>;
}

export interface FilterPopoverProps {
  readonly perspective: TaskPerspective;
  readonly activeCount: number;
  readonly onSelectPerspective: (perspective: TaskPerspective) => void;
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly statusCounts: Readonly<Record<TaskStatus, number>>;
  readonly onToggleStatus: (status: TaskStatus) => void;
  readonly onClearStatuses: () => void;
  readonly archivedCount?: number;
  readonly workerToken: string | null;
  readonly onClearWorker: () => void;
  readonly isolated: boolean;
  readonly onClearIsolation: () => void;
}

export function FilterPopover(props: FilterPopoverProps) {
  const {
    perspective,
    activeCount,
    onSelectPerspective,
    statuses,
    statusCounts,
    onToggleStatus,
    onClearStatuses,
    archivedCount = 0,
    workerToken,
    onClearWorker,
    isolated,
    onClearIsolation,
  } = props;
  /* A non-default filter is either an explicit perspective or one selected
     status. The trigger states how many are applied, never the raw total. */
  const nonDefaultCount =
    statuses.size + Number(perspective === "active") + Number(workerToken !== null) + Number(isolated);
  const filterLabel =
    nonDefaultCount === 0
      ? "Filter Tasks"
      : `Filter, ${nonDefaultCount} non-default filter${nonDefaultCount === 1 ? "" : "s"}`;

  const showAll = perspective !== "active";
  const allButton = useRef<HTMLButtonElement>(null);
  const clear = (reset: () => void) => {
    allButton.current?.focus({ preventScroll: true });
    reset();
  };
  const clearAll = (): void => {
    if (perspective !== "all") onSelectPerspective("all");
    onClearStatuses();
    if (workerToken !== null) onClearWorker();
    if (isolated) onClearIsolation();
  };

  return (
    <div className="workspace-filter">
      <Popover
        label="Filters"
        className="workspace-filter-popover"
        trigger={
          <button
            type="button"
            className="workspace-filter-trigger workspace-bar-action"
            data-active={nonDefaultCount > 0 || undefined}
            aria-label={filterLabel}
            title={filterLabel}
          >
            <SlidersHorizontal size={14} strokeWidth={1.75} aria-hidden="true" />
            <span>Filter</span>
            {nonDefaultCount > 0 ? (
              <span className="workspace-filter-count tabular" aria-hidden="true">
                {nonDefaultCount}
              </span>
            ) : null}
          </button>
        }
      >
        <section className="workspace-filter-section">
          <div className="perspective-switch" role="group" aria-label="Focus perspective">
            <button
              type="button"
              className="perspective-btn"
              ref={allButton}
              data-active={showAll}
              aria-pressed={showAll}
              onClick={() => onSelectPerspective("all")}
              title={
                archivedCount > 0
                  ? `All canvas tasks · ${formatCount(archivedCount)} archived in History and List`
                  : "Every loaded Task"
              }
            >
              <span>All</span>
            </button>
            <button
              type="button"
              className="perspective-btn"
              data-active={perspective === "active"}
              aria-pressed={perspective === "active"}
              onClick={() => onSelectPerspective("active")}
              title="Claimed (Starting, Running, Idle, Closing), Held, and Queued Tasks"
            >
              <span>Active &amp; Blocked</span>
              <span className="tabular">{formatCount(activeCount)}</span>
            </button>
          </div>
        </section>

        <section className="workspace-filter-section">
          <div className="workspace-filter-label">
            <span>Status</span>
            {nonDefaultCount > 0 && (
              <button type="button" className="workspace-filter-clear" onClick={() => clear(clearAll)}>Clear filters</button>
            )}
          </div>
          <StatusMenu statuses={statuses} counts={statusCounts} onToggle={onToggleStatus} />
        </section>

        {workerToken === null && !isolated ? null : (
          <div className="island-tokens workspace-filter-tokens">
            {workerToken === null ? null : (
              <span className="island-token">
                <Cpu size={11} strokeWidth={1.75} aria-hidden="true" />
                <span className="island-token-label">{workerToken}</span>
                <button
                  type="button"
                  className="island-token-clear"
                  aria-label={`Clear ${workerToken}`}
                  onClick={() => clear(onClearWorker)}
                >
                  <X size={10} strokeWidth={1.75} aria-hidden="true" />
                </button>
              </span>
            )}
            {isolated ? (
              <span className="island-token" data-tone="isolate">
                <span className="island-token-label">Lineage isolated</span>
                <button
                  type="button"
                  className="island-token-clear"
                  aria-label="Clear lineage isolation"
                  onClick={() => clear(onClearIsolation)}
                >
                  <X size={10} strokeWidth={1.75} aria-hidden="true" />
                </button>
              </span>
            ) : null}
          </div>
        )}
      </Popover>
    </div>
  );
}
