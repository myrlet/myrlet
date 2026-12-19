/**
 * Standalone Schedules management modal (`GET/POST/PATCH/DELETE /v1/schedules`).
 *
 * Schedules are standalone records that create ordinary Tasks when due.
 * Pause/resume, creation, and deletion all send caller-scoped Idempotency-Keys.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { CalendarClock, Pause, Play, Plus, RefreshCw, Trash2, X } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { CreateScheduleRequest, RoleRecord, ScheduleRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError, isAbortError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { Dialog } from "../../shared/ui/Dialog";

export interface SchedulesModalProps {
  readonly clientRef: RefObject<HubClient | null>;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly canManage: boolean;
  readonly returnFocusRef?: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
}

function newIdempotencyKey(prefix: string): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `${prefix}-${crypto.randomUUID()}`;
  }
  return `${prefix}-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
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
  spaces,
  canManage,
  returnFocusRef,
  onClose,
}: SchedulesModalProps) {
  const [schedules, setSchedules] = useState<ScheduleRecord[]>([]);
  const [roles, setRoles] = useState<RoleRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);

  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [spaceId, setSpaceId] = useState(spaces[0]?.id ?? "general");
  const [roleName, setRoleName] = useState("");
  const [title, setTitle] = useState("");
  const [prompt, setPrompt] = useState("");
  const [nextRunLocal, setNextRunLocal] = useState("");
  const [repeatMinutes, setRepeatMinutes] = useState("");
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);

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
      const [schedRes, rolesRes] = await Promise.all([
        client.listSchedules(signal),
        client.listRoles(signal).catch(() => ({ roles: [] })),
      ]);
      if (signal?.aborted) return;
      setSchedules(schedRes.schedules);
      setRoles(rolesRes.roles);
      setSelectedId((prev) =>
        prev && schedRes.schedules.some((s) => s.id === prev) ? prev : schedRes.schedules[0]?.id ?? null,
      );
    } catch (err: unknown) {
      if (isAbortError(err)) return;
      if (err instanceof HubApiError && err.status === 404) {
        setSchedules([]);
        setCreating(false);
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
    () => (creating ? null : schedules.find((s) => s.id === selectedId) ?? null),
    [creating, schedules, selectedId],
  );

  const handleToggleEnabled = async (schedule: ScheduleRecord) => {
    const client = clientRef.current;
    if (!client || busy) return;
    setBusy(true);
    setActionError(null);
    try {
      const updated = await client.updateSchedule(
        schedule.id,
        { enabled: !schedule.enabled },
        newIdempotencyKey("web-sched-toggle"),
      );
      setSchedules((prev) => prev.map((s) => (s.id === updated.id ? updated : s)));
    } catch (err: unknown) {
      setActionError(describeHubError(err, "Failed to update Schedule."));
    } finally {
      setBusy(false);
    }
  };

  const handleDelete = async (id: string) => {
    const client = clientRef.current;
    if (!client || busy) return;
    setBusy(true);
    setActionError(null);
    try {
      await client.deleteSchedule(id, newIdempotencyKey("web-sched-del"));
      setSchedules((prev) => {
        const next = prev.filter((s) => s.id !== id);
        setSelectedId(next[0]?.id ?? null);
        return next;
      });
      setConfirmDelete(false);
    } catch (err: unknown) {
      setActionError(describeHubError(err, "Failed to delete Schedule."));
    } finally {
      setBusy(false);
    }
  };

  const handleCreate = async () => {
    const client = clientRef.current;
    if (!client || busy) return;
    if (!name.trim() || !title.trim() || !prompt.trim()) {
      setActionError("Name, Task title, and Task prompt are required.");
      return;
    }
    const nextTriggerAtMs = nextRunLocal ? new Date(nextRunLocal).getTime() : Date.now() + 3_600_000;
    if (!Number.isFinite(nextTriggerAtMs)) {
      setActionError("Invalid next trigger date/time.");
      return;
    }
    let repeatEverySeconds: number | null = null;
    if (repeatMinutes.trim() !== "") {
      const mins = Number(repeatMinutes);
      if (!Number.isFinite(mins) || mins < 1) {
        setActionError("Repeat interval must be at least 1 minute.");
        return;
      }
      repeatEverySeconds = Math.round(mins * 60);
    }
    const req: CreateScheduleRequest = {
      name: name.trim(),
      nextTriggerAtMs,
      repeatEverySeconds,
      enabled: true,
      definition: {
        title: title.trim(),
        prompt: prompt.trim(),
        spaceId: spaceId || undefined,
        role: roleName || undefined,
      },
    };
    setBusy(true);
    setActionError(null);
    try {
      const created = await client.createSchedule(req, newIdempotencyKey("web-sched-new"));
      setSchedules((prev) => [created, ...prev]);
      setSelectedId(created.id);
      setCreating(false);
      setName("");
      setTitle("");
      setPrompt("");
      setRepeatMinutes("");
    } catch (err: unknown) {
      setActionError(describeHubError(err, "Failed to create Schedule."));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      onClose={onClose}
      className="prompts-modal roles-modal"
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
              Standalone schedules that create ordinary Tasks when due.
            </p>
          </div>
        </div>
        <div className="prompts-modal-header-actions">
          {canManage && !error && !loading && (
            <button
              type="button"
              className="button button-sm button-primary"
              onClick={() => {
                setCreating(true);
                setConfirmDelete(false);
                setActionError(null);
              }}
              disabled={busy}
            >
              <Plus size={13} aria-hidden="true" />
              <span>New Schedule</span>
            </button>
          )}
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
            <ul className="roles-list" role="listbox" aria-label="Configured Schedules">
              {schedules.map((s) => {
                const active = !creating && s.id === selectedId;
                return (
                  <li key={s.id}>
                    <button
                      type="button"
                      className="roles-list-item"
                      data-active={active || undefined}
                      aria-selected={active}
                      onClick={() => {
                        setCreating(false);
                        setConfirmDelete(false);
                        setActionError(null);
                        setSelectedId(s.id);
                      }}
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
          {actionError && (
            <div className="alert alert-error hub-surface-alert" role="alert">
              <span>{actionError}</span>
            </div>
          )}

          {creating ? (
            <form
              className="roles-form"
              onSubmit={(e) => {
                e.preventDefault();
                void handleCreate();
              }}
            >
              <div className="roles-form-header">
                <h3>Create Schedule</h3>
                <div className="roles-form-actions">
                  <button type="button" className="button button-sm button-ghost" onClick={() => setCreating(false)} disabled={busy}>
                    Cancel
                  </button>
                  <button type="submit" className="button button-sm button-primary" disabled={busy}>
                    {busy ? "Creating…" : "Create Schedule"}
                  </button>
                </div>
              </div>

              <div className="roles-form-grid">
                <label className="roles-field">
                  <span>Schedule name</span>
                  <input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="Nightly health check" required />
                </label>

                <label className="roles-field">
                  <span>Space</span>
                  <select className="input" value={spaceId} onChange={(e) => setSpaceId(e.target.value)}>
                    {spaces.map((s) => (
                      <option key={s.id} value={s.id}>{s.name} ({s.id})</option>
                    ))}
                  </select>
                </label>

                <label className="roles-field">
                  <span>Role blueprint (optional)</span>
                  <select className="input" value={roleName} onChange={(e) => setRoleName(e.target.value)}>
                    <option value="">None</option>
                    {roles.map((r) => (
                      <option key={r.name} value={r.name}>{r.name}</option>
                    ))}
                  </select>
                </label>

                <label className="roles-field">
                  <span>Repeat every (minutes, optional)</span>
                  <input
                    type="number"
                    min={1}
                    className="input mono"
                    value={repeatMinutes}
                    onChange={(e) => setRepeatMinutes(e.target.value)}
                    placeholder="Leave blank for one-shot"
                  />
                </label>

                <label className="roles-field roles-field-full">
                  <span>Next trigger time (optional, defaults to +1h)</span>
                  <input
                    type="datetime-local"
                    className="input mono"
                    value={nextRunLocal}
                    onChange={(e) => setNextRunLocal(e.target.value)}
                  />
                </label>

                <label className="roles-field roles-field-full">
                  <span>Task title</span>
                  <input className="input" value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Run daily audit" required />
                </label>

                <label className="roles-field roles-field-full">
                  <span>Task prompt</span>
                  <textarea
                    className="docs-textarea mono"
                    style={{ minHeight: 120 }}
                    value={prompt}
                    onChange={(e) => setPrompt(e.target.value)}
                    placeholder="Instructions for each scheduled Task…"
                    required
                  />
                </label>
              </div>
            </form>
          ) : selected ? (
            <div className="roles-detail">
              <div className="roles-detail-head">
                <div>
                  <h3 className="roles-detail-title">{selected.name}</h3>
                  <p className="roles-detail-desc mono">{selected.id}</p>
                </div>
                {canManage && !error && !loading && (
                  <div className="roles-detail-actions">
                    <button
                      type="button"
                      className="button button-sm"
                      disabled={busy}
                      onClick={() => void handleToggleEnabled(selected)}
                    >
                      {selected.enabled ? <Pause size={13} aria-hidden="true" /> : <Play size={13} aria-hidden="true" />}
                      <span>{selected.enabled ? "Pause" : "Resume"}</span>
                    </button>
                    {confirmDelete ? (
                      <span className="roles-confirm-delete">
                        <button
                          type="button"
                          className="button button-sm button-danger"
                          disabled={busy}
                          onClick={() => void handleDelete(selected.id)}
                        >
                          Confirm delete
                        </button>
                        <button type="button" className="button button-sm button-ghost" onClick={() => setConfirmDelete(false)}>
                          Cancel
                        </button>
                      </span>
                    ) : (
                      <button
                        type="button"
                        className="button button-sm button-ghost"
                        aria-label={`Delete schedule ${selected.name}`}
                        onClick={() => setConfirmDelete(true)}
                      >
                        <Trash2 size={14} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                )}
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
            </div>
          ) : (
            <div className="hub-empty-hint">
              Select a Schedule or create a new one.
            </div>
          )}
        </section>
      </div>
    </Dialog>
  );
}
