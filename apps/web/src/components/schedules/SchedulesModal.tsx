/**
 * Standalone Schedules read-only monitor (`GET /v1/schedules`).
 *
 * Schedules create ordinary Tasks when due. Creation, pause/resume, retiming,
 * and deletion remain on the CLI and Owner Agents under the Web UI's
 * Observe + Light Actions boundary.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { CalendarClock, Copy, RefreshCw, X } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { ScheduleRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError, isAbortError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import { Dialog } from "../../shared/ui/Dialog";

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

export function SchedulesModal({
  clientRef,
  returnFocusRef,
  onClose,
  onCopyText,
}: SchedulesModalProps) {
  const [schedules, setSchedules] = useState<ScheduleRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);

  const closeRef = useRef<HTMLButtonElement | null>(null);

  const loadAll = useCallback(async (signal?: AbortSignal) => {
    const client = clientRef.current;
    if (!client) {
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const schedRes = await client.listSchedules(signal);
      if (signal?.aborted) return;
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
  }, [loadAll]);

  const selected = useMemo(
    () => schedules.find((s) => s.id === selectedId) ?? null,
    [schedules, selectedId],
  );
  const cliCommands = selected
    ? `myrlet update schedule:${selected.id} --schedule-enabled ${selected.enabled ? "false" : "true"}\nmyrlet delete schedule:${selected.id}`
    : `myrlet create schedule --name "Nightly audit" --file task.json --next-trigger-at-ms "<ms>"`;

  return (
    <Dialog
      onClose={onClose}
      className={`prompts-modal roles-modal${!loading && !schedules.length ? " schedules-empty" : ""}`}
      label="Schedules"
      initialFocus={closeRef}
      returnFocus={returnFocusRef}
    >
      <header className="prompts-modal-header">
        <div className="prompts-modal-heading">
          <CalendarClock size={16} strokeWidth={1.8} aria-hidden="true" />
          <div className="prompts-modal-title-group">
            <h2 className="prompts-modal-title">Schedules</h2>
            <p className="prompts-modal-sub">
              Read-only monitoring · Create, pause, resume, or delete standalone Schedules with the CLI or an Owner Agent.
            </p>
          </div>
        </div>
        <div className="prompts-modal-header-actions">
          <button
            type="button"
            className="icon-button"
            aria-label="Refresh Schedules"
            title="Refresh"
            onClick={() => void loadAll()}
            disabled={loading}
          >
            <RefreshCw size={15} className={loading ? "spin" : undefined} aria-hidden="true" />
          </button>
          <button
            ref={closeRef}
            type="button"
            className="icon-button"
            aria-label="Close Schedules"
            onClick={onClose}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>
      </header>

      {error && (
        <div className="alert alert-error hub-surface-alert" role="alert">
          <span>{error}</span>
          <button type="button" className="button button-sm" onClick={() => void loadAll()}>
            Retry
          </button>
        </div>
      )}

      <div className="prompts-modal-body">
        <aside className="prompts-scope-rail roles-rail" aria-label="Schedule list">
          {loading && schedules.length === 0 ? (
            <p className="hub-empty-hint">Loading Schedules…</p>
          ) : schedules.length === 0 ? (
            <div className="hub-empty-hint">
              <p>No standalone Schedules configured.</p>
            </div>
          ) : (
            <ul className="roles-list" aria-label="Configured Schedules">
              {schedules.map((s) => {
                const active = s.id === selectedId;
                return (
                  <li key={s.id}>
                    <button
                      type="button"
                      className="roles-list-item"
                      data-active={active || undefined}
                      aria-pressed={active}
                      onClick={() => setSelectedId(s.id)}
                    >
                      <span className="roles-list-name">{s.name}</span>
                      <span className="roles-list-meta">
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

        <section className="prompts-preview-pane roles-detail-pane">
          {selected ? (
            <div className="roles-detail">
              <div className="roles-detail-head">
                <div>
                  <h3 className="roles-detail-title">{selected.name}</h3>
                  <p className="roles-detail-desc mono">{selected.id}</p>
                </div>
              </div>

              <dl className="roles-spec-grid">
                <div>
                  <dt>Status</dt>
                  <dd>{selected.enabled ? "Enabled" : "Paused"}</dd>
                </div>
                <div>
                  <dt>Cadence</dt>
                  <dd>{formatRepeat(selected.repeatEverySeconds)}</dd>
                </div>
                <div>
                  <dt>Next Trigger</dt>
                  <dd className="tabular">
                    {selected.nextTriggerAtMs ? formatCompactDateTime(selected.nextTriggerAtMs) : "None"}
                  </dd>
                </div>
                <div>
                  <dt>Target Space</dt>
                  <dd className="mono">{selected.definition.spaceId ?? "general"}</dd>
                </div>
              </dl>

              <div className="roles-cli-box">
                <span className="roles-cli-label">Task Template · {selected.definition.title}</span>
                <pre style={{ margin: 0, whiteSpace: "pre-wrap", fontSize: 12.5, fontFamily: "var(--font-mono)" }}>
                  {selected.definition.prompt}
                </pre>
              </div>

              <div className="roles-cli-box">
                <span className="roles-cli-label">Manage with CLI or Owner Agent</span>
                <div className="roles-cli-row">
                  <pre style={{ margin: 0, whiteSpace: "pre-wrap", fontSize: 12, fontFamily: "var(--font-mono)" }}>
                    {cliCommands}
                  </pre>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label="Copy Schedule commands"
                    onClick={() => onCopyText("Schedule commands", cliCommands)}
                  >
                    <Copy size={14} aria-hidden="true" />
                  </button>
                </div>
              </div>
            </div>
          ) : (
            <div className="hub-empty-hint">
              {!!schedules.length && <p>Select a Schedule to inspect it.</p>}
              <div className="roles-cli-box">
                <span className="roles-cli-label">Create with CLI or Owner Agent</span>
                <div className="roles-cli-row">
                  <pre style={{ margin: 0, whiteSpace: "pre-wrap", fontSize: 12, fontFamily: "var(--font-mono)" }}>
                    {cliCommands}
                  </pre>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label="Copy Schedule command"
                    onClick={() => onCopyText("Schedule command", cliCommands)}
                  >
                    <Copy size={14} aria-hidden="true" />
                  </button>
                </div>
              </div>
            </div>
          )}
        </section>
      </div>
    </Dialog>
  );
}
