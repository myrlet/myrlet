import { ChevronRight } from "lucide-react";
import type { ActivityItem } from "../../../api/types";
import { ActivityRow } from "../ActivityRow";
import type { ActivityTabViewProps } from "../ActivityTabView";
import { ActivityRounds } from "./ActivityRounds";
import { ReasoningGroupSummary, ToolGroupSummary } from "./activityGroups";
import type { useActivityTimeline } from "./useActivityTimeline";

type StreamProps = ReturnType<typeof useActivityTimeline>["stream"] &
  Pick<ActivityTabViewProps, "clientRef" | "onCopyText" | "onOpenWide">;

export function ActivityStream({
  listRef, timelineEntries, rounds, task, clientRef, onCopyText, onOpenWide, roundScoped, filtered,
  roundOpenBySeq, handleToggleRound, toggleSection, nativeChildren, expanded, located, toggle,
  contextAction, groupContextAction, durationReferences, openDisclosures, setOpenDisclosures,
}: StreamProps) {
  function row(item: ActivityItem, onShowContext?: (seq: number) => void) {
    return (
      <ActivityRow
        key={item.seq}
        item={item}
        nativeChild={nativeChildren.has(item.seq)}
        expanded={expanded.has(item.seq)}
        located={located === item.seq}
        onToggle={toggle}
        onCopyText={onCopyText}
        onShowContext={onShowContext}
        onOpenWide={onOpenWide}
        durationReferenceMs={durationReferences.get(item.seq)}
      />
    );
  }

  return (
    <ul ref={listRef} className="activity-list" aria-label="Harness Activity timeline">
      <ActivityRounds entries={timelineEntries} rounds={rounds} task={task} clientRef={clientRef} onCopyText={onCopyText} latest={roundScoped ? null : task.rounds.observed}
        filtered={filtered} openBySeq={roundOpenBySeq} onToggleRound={handleToggleRound} toggleSection={toggleSection}>
        {entry => entry.kind === "single" ? row(entry.item, contextAction) : (
          <li
            key={`${entry.kind}-${entry.items[0].seq}`}
            className={`activity-row ${entry.kind === "turnBoundary" ? "activity-turn-group" : "activity-reasoning-group"}`}
            data-kind={entry.items[0].kind}
            data-source-round={entry.items[0].roundNumber}
            data-disclosure-seq={entry.items[0].seq}
          >
            <details
              className="activity-disclosure"
              open={openDisclosures.has(entry.items[0].seq)}
              onToggle={event => {
                const seq = entry.items[0].seq;
                const isOpen = event.currentTarget.open;
                setOpenDisclosures(cur => {
                  if (cur.has(seq) === isOpen) return cur;
                  const next = new Set(cur);
                  if (isOpen) next.add(seq);
                  else next.delete(seq);
                  return next;
                });
              }}
            >
              {entry.kind === "turnBoundary" ? (
                <summary className="turn-boundary" title="Turn end and start"
                  aria-label={`Round ${entry.items[0].roundNumber} · Turn end and start · #${entry.items[0].seq}–${entry.items[1].seq}`}>
                  <ChevronRight size={12} className="log-chevron" aria-hidden />
                </summary>
              ) : entry.kind === "read" || entry.kind === "shell" ? (
                <ToolGroupSummary items={entry.items} name={entry.kind}
                  durationReferenceMs={durationReferences.get(entry.items[0].seq)} />
              ) : <ReasoningGroupSummary items={entry.items}
                durationReferenceMs={durationReferences.get(entry.items[0].seq)} />}
              <ul className="activity-children">
                {entry.items.map(item => row(item, groupContextAction))}
              </ul>
            </details>
          </li>
        )}
      </ActivityRounds>
    </ul>
  );
}
