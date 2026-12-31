/**
 * Standalone Schedules read-only monitor (`GET /v1/schedules`).
 *
 * Schedules create ordinary Tasks when due. Creation, pause/resume, retiming,
 * and deletion remain on the CLI and Owner Agents under the Web UI's
 * Observe + Light Actions boundary.
 */

import { EmptyState } from "../../shared/ui/EmptyState";
import { useCallback, useEffect, useMemo, useState } from "react";
import type { RefObject } from "react";
import { CalendarClock } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { ScheduleRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError, isAbortError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import { MasterDetail } from "../../shared/ui/PanelLayout";
import { SettingsDialog, PropertyList } from "../../shared/ui/SettingsDialog";
import { CommandBlock } from "../CommandBlock";

export interface SchedulesModalProps {
  readonly clientRef: RefObject<HubClient | null>;
  readonly returnFocusRef?: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

function formatRepeat(seconds: number | null): string {
  if (!seconds) return "One-shot";
  if (seconds % 86400 === 0) return `Every ${seconds / 86400}d`;
  if (seconds % 3600 === 0) return `Every ${seconds / 3600}h`;
  if (seconds % 60 === 0) return `Every ${seconds / 60}m`;
  return `Every ${seconds}s`;
}

const schedulesSessionCache = new WeakMap<HubClient, ScheduleRecord[]>();

export function SchedulesModal({
  clientRef,
  returnFocusRef,
  onClose,
  onCopyText,
}: SchedulesModalProps) {
  const initialCached = clientRef.current ? schedulesSessionCache.get(clientRef.current) : undefined;
  const [schedules, setSchedules] = useState<ScheduleRecord[]>(() => initialCached ?? []);
  const [loading, setLoading] = useState(() => !initialCached);
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(() => initialCached?.[0]?.id ?? null);
  const [version, setVersion] = useState(0);


  const loadAll = useCallback(async (signal?: AbortSignal) => {
    const client = clientRef.current;
    if (!client) {
      setLoading(false);
      return;
    }
    setLoading((prev) => prev || !schedulesSessionCache.has(client));
    setError(null);
    try {
      const schedRes = await client.listSchedules(signal);
      if (signal?.aborted) return;
      schedulesSessionCache.set(client, schedRes.schedules);
      setSchedules(schedRes.schedules);
      setSelectedId((prev) =>
        prev && schedRes.schedules.some((s) => s.id === prev) ? prev : schedRes.schedules[0]?.id ?? null,
      );
    } catch (err: unknown) {
      if (isAbortError(err)) return;
      if (err instanceof HubApiError && err.status === 404) {
        setSchedules([]);
        setError("Schedules are unavailable on this Hub.");
      } else setError(describeHubError(err, "Failed to load Schedules."));
    } finally {
      if (!signal?.aborted) setLoading(false);
    }
  }, [clientRef]);

  useEffect(() => {
    const controller = new AbortController();
    void loadAll(controller.signal);
    return () => controller.abort();
  }, [loadAll, version]);

  const selected = useMemo(
    () => schedules.find((s) => s.id === selectedId) ?? null,
    [schedules, selectedId],
  );
  const toggleCommand = selected
    ? `myrlet update schedule:${selected.id} --schedule-enabled ${selected.enabled ? "false" : "true"}`
    : null;
  const deleteCommand = selected ? `myrlet delete schedule:${selected.id}` : null;
  const createCommand = `myrlet create schedule --name "Nightly audit" --file task.json --next-trigger-at-ms "<ms>"`;

  const upcoming24h = useMemo(() => {
    const now = Date.now();
    const horizon = 24 * 3600_000;
    return schedules
      .filter((s): s is ScheduleRecord & { nextTriggerAtMs: number } =>
        s.enabled && s.nextTriggerAtMs != null && s.nextTriggerAtMs >= now && s.nextTriggerAtMs <= now + horizon,
      )
      .map((s) => ({
        schedule: s,
        triggerAt: s.nextTriggerAtMs,
        pct: Math.max(2, Math.min(98, ((s.nextTriggerAtMs - now) / horizon) * 100)),
      }));
  }, [schedules]);

  return (
    <SettingsDialog wide label="Schedules" icon={<CalendarClock size={16} aria-hidden />}
      description="Read-only monitoring · Create, pause, resume, or delete standalone Schedules with the CLI or an Owner Agent."
      onClose={onClose} returnFocus={returnFocusRef} error={error} busy={loading} onRefresh={() => setVersion((v) => v + 1)}
      compact={!loading && !schedules.length}>
      {upcoming24h.length > 0 && (
        <div className="schedule-ruler-24h" aria-label="Upcoming 24 hours schedule triggers">
          <span className="schedule-ruler-label mono">Now</span>
          <div className="schedule-ruler-track">
            {upcoming24h.map(({ schedule, triggerAt, pct }) => (
              <button
                key={schedule.id}
                type="button"
                className="schedule-ruler-dot"
                data-selected={schedule.id === selectedId || undefined}
                style={{ left: `${pct}%` }}
                title={`${schedule.name} · ${formatCompactDateTime(triggerAt)}`}
                aria-label={`${schedule.name} at ${formatCompactDateTime(triggerAt)}`}
                onClick={() => setSelectedId(schedule.id)}
              />
            ))}
          </div>
          <span className="schedule-ruler-label mono">+24h</span>
        </div>
      )}
      <MasterDetail>
        <aside className="settings-rail" aria-label="Schedule list">
          {loading && schedules.length === 0 ? (
            <EmptyState>Loading Schedules…</EmptyState>
          ) : schedules.length === 0 ? (
            <EmptyState>No standalone Schedules configured.</EmptyState>
          ) : (
            <ul className="settings-list" aria-label="Configured Schedules">
              {schedules.map((s) => {
                const active = s.id === selectedId;
                return (
                  <li key={s.id}>
                    <button
                      type="button"
                      className="flex flex-col gap-1"
                      aria-pressed={active}
                      onClick={() => setSelectedId(s.id)}
                    >
                      <span className="font-semibold">{s.name}</span>
                      <span className="flex flex-wrap gap-1">
                        <span className={s.enabled ? "hub-pill hub-pill-accent" : "hub-pill"}>
                          {s.enabled ? "Enabled" : "Paused"}
                        </span>
                        <span className="hub-pill">{formatRepeat(s.repeatEverySeconds)}</span>
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </aside>

        <section className="settings-detail">
          {selected && <>
            <header className="flex flex-col gap-1 border-b border-subtle pb-3">
              <h3>{selected.name}</h3>
              <p className="mono text-secondary">{selected.id}</p>
            </header>
            <PropertyList items={[
              ["Status", selected.enabled ? "Enabled" : "Paused"],
              ["Cadence", formatRepeat(selected.repeatEverySeconds)],
              ["Next Trigger", <span className="tabular">{selected.nextTriggerAtMs ? formatCompactDateTime(selected.nextTriggerAtMs) : "None"}</span>],
              ["Target Space", <span className="mono">{selected.definition.spaceId ?? "general"}</span>],
            ]} />
            <div className="flex flex-col gap-2 border-t border-subtle pt-3">
              <span className="text-secondary">Task Template · {selected.definition.title}</span>
              <pre>{selected.definition.prompt}</pre>
            </div>
          </>}
          {selected && toggleCommand && deleteCommand ? (
            <>
              <CommandBlock
                title={`${selected.enabled ? "Pause" : "Resume"} with CLI`}
                command={toggleCommand}
                label={selected.enabled ? "Copy pause command" : "Copy resume command"}
                onCopy={() => onCopyText(selected.enabled ? "Pause Schedule command" : "Resume Schedule command", toggleCommand)}
              />
              <CommandBlock
                title="Delete with CLI"
                command={deleteCommand}
                label="Copy delete command"
                onCopy={() => onCopyText("Delete Schedule command", deleteCommand)}
              />
            </>
          ) : (
            <CommandBlock
              title="Create with CLI or Owner Agent"
              command={createCommand}
              label="Copy Schedule command"
              onCopy={() => onCopyText("Schedule command", createCommand)}
            />
          )}
        </section>
      </MasterDetail>
    </SettingsDialog>
  );
}
