/**
 * Activity's run telemetry bar: the claim and run facts merged into one
 * non-wrapping line (`Executor · Tokens · Slot`), with a `Details` reveal for
 * Duration, Model, Session ID, Claimed At, and the token breakdown.
 *
 * Every value is a Hub fact; a missing claim or run record is stated in one
 * sentence instead of empty rows, and an unfinished duration stays `—`. The Hub
 * records no separate run identifier, so nothing invents one: the Harness
 * session ID is the only run-scoped identity and it stays labelled as such.
 */

import { useEffect, useId, useRef, useState } from "react";
import { ChevronDown, X } from "lucide-react";

import type { RunEndOutcome, TaskRecord } from "../../api/types";
import { useEscapeLayer } from "../../state/useEscapeLayer";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import {
  CANCEL_STATE_LABELS,
  RUN_END_OUTCOME_LABELS,
  formatDuration,
  formatTimestamp,
} from "../../format";

/* --------------------------------------------------------------------- */
/* Run telemetry                                                          */
/* --------------------------------------------------------------------- */

const NUMBER_FMT = new Intl.NumberFormat("en-US");

/** Compact input+output token total from the Harness's own report; cache stays separate in Details. */
function tokenTotal(task: TaskRecord): string {
  const usage = task.run?.usage ?? null;
  if (usage === null) {
    return "—";
  }
  const primary = [usage.inputTokens, usage.outputTokens].filter(
    (value): value is number => value !== null,
  );
  if (primary.length > 0) {
    return NUMBER_FMT.format(primary.reduce((sum, value) => sum + value, 0));
  }
  const fallback = [
    usage.cacheReadTokens,
    usage.cacheWriteTokens,
    usage.reasoningTokens,
  ].filter((value): value is number => value !== null);
  if (fallback.length === 0) {
    return "—";
  }
  return NUMBER_FMT.format(fallback.reduce((sum, value) => sum + value, 0));
}

export function RunTelemetry({ task }: { readonly task: TaskRecord }) {
  const [open, setOpen] = useState(false);
  const run = task.run;
  const executorKind = run?.executorKind ?? task.executorKind ?? null;

  const isLiveRunning =
    task.status === "dispatched" && run?.startedAtMs != null && run.endedAtMs == null;
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    if (!isLiveRunning) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, [isLiveRunning, task.id]);

  if (run === null && task.claimedWorkerId === null) {
    return (
      <section className="run-telemetry" data-empty="true" aria-label="Run telemetry">
        <p className="run-telemetry-empty">
          No claim or run record. The Process executor reports none, and a Harness that
          emits no structured output leaves this empty.
        </p>
      </section>
    );
  }

  const duration =
    isLiveRunning && run.startedAtMs != null
      ? formatDuration(run.startedAtMs, nowMs)
      : run === null
        ? "—"
        : formatDuration(run.startedAtMs, run.endedAtMs);

  // One non-wrapping line: the identity and the two compact counters. Duration
  // and the rest live behind Details so the bar never wraps in the 380–420px
  // workbench column.
  const facts: readonly { label: string; value: string }[] = [
    { label: "Tokens", value: tokenTotal(task) },
    { label: "Slot", value: task.slotId ?? "—" },
  ];

  // The final native turn's ending, observed by the Harness's adapter. Absent is unknown and
  // stays unshown: it is never a success or failure verdict for the Task or its Deliverable.
  const endOutcome = run?.endOutcome ?? null;
  const endFact: { label: string; value: string; tone?: RunEndOutcome } | null =
    endOutcome === null
      ? null
      : { label: "Outcome", value: RUN_END_OUTCOME_LABELS[endOutcome], tone: endOutcome };

  return (
    <section className="run-telemetry" aria-label="Run telemetry">
      <div className="run-telemetry-bar">
        <span className="run-telemetry-fact run-telemetry-executor">
          <span className="visually-hidden">Executor</span>
          <span className="run-telemetry-value">
            {executorKind === null ? (
              "Unknown"
            ) : (
              <>
                <span className="run-telemetry-harness-glyph" aria-hidden="true">
                  <HarnessGlyph kind={executorKind} />
                </span>
                <span>{harnessName(executorKind)}</span>
              </>
            )}
          </span>
        </span>
        {facts.map((fact) => (
          <span className="run-telemetry-fact" key={fact.label}>
            <span className="visually-hidden">{fact.label}</span>
            <span className="run-telemetry-value tabular">{fact.value}{fact.label === "Tokens" && fact.value !== "—" ? " tok" : ""}</span>
          </span>
        ))}
        <span className="header-spacer" />
        <button
          type="button"
          className="run-telemetry-toggle"
          aria-expanded={open}
          aria-controls="run-telemetry-details"
          onClick={() => setOpen((current) => !current)}
        >
          Details
          <ChevronDown
            size={12}
            strokeWidth={1.75}
            aria-hidden="true"
            className="run-telemetry-chevron"
            data-open={open ? "true" : "false"}
          />
        </button>
      </div>
      {open ? (
        <div className="run-telemetry-details" id="run-telemetry-details">
        {endFact === null ? null : (
          <span
            className="run-telemetry-fact run-telemetry-end"
            data-tone={endFact.tone}
            title="How the final native Harness turn ended; not a Task success verdict"
          >
            <span className="run-telemetry-label">{endFact.label}</span>
            <span className="run-telemetry-value run-telemetry-end-value">{endFact.value}</span>
          </span>
        )}
          <span className="run-telemetry-detail">
            <span className="run-telemetry-label">Duration</span>
            <span className="run-telemetry-value tabular">{duration}</span>
          </span>
          <span className="run-telemetry-detail">
            <span className="run-telemetry-label">Model</span>
            <span className="run-telemetry-value mono">
              {run?.model ?? <span className="cell-empty">— (not emitted)</span>}
            </span>
          </span>
          <span className="run-telemetry-detail">
            <span className="run-telemetry-label">Harness session ID</span>
            <span className="run-telemetry-value mono">
              {run?.sessionId ?? <span className="cell-empty">— (not emitted)</span>}
            </span>
          </span>
          <span className="run-telemetry-detail">
            <span className="run-telemetry-label">Claimed At</span>
            <span className="run-telemetry-value mono">
              {task.claimedAtMs === null ? (
                <span className="cell-empty">—</span>
              ) : (
                formatTimestamp(task.claimedAtMs)
              )}
            </span>
          </span>
          {run?.usage != null ? (
            <span className="run-telemetry-detail">
              <span className="run-telemetry-label">Token breakdown</span>
              <span className="run-telemetry-value mono tabular">
                {[
                  run.usage.inputTokens !== null ? `in ${NUMBER_FMT.format(run.usage.inputTokens)}` : null,
                  run.usage.outputTokens !== null ? `out ${NUMBER_FMT.format(run.usage.outputTokens)}` : null,
                  run.usage.cacheReadTokens !== null ? `cache read ${NUMBER_FMT.format(run.usage.cacheReadTokens)}` : null,
                  run.usage.cacheWriteTokens !== null ? `cache write ${NUMBER_FMT.format(run.usage.cacheWriteTokens)}` : null,
                  run.usage.reasoningTokens !== null ? `reasoning ${NUMBER_FMT.format(run.usage.reasoningTokens)}` : null,
                ]
                  .filter((part): part is string => part !== null)
                  .join(" · ") || "—"}
              </span>
            </span>
          ) : null}
          {task.cancelState == null && task.status !== "cancelled" ? null : (
            <span className="run-telemetry-detail">
              <span className="run-telemetry-label">Cancel</span>
              <span className="run-telemetry-value">
                {task.cancelState == null
                  ? "Answer not recorded"
                  : CANCEL_STATE_LABELS[task.cancelState]}
              </span>
            </span>
          )}
          {task.cancelReason == null || task.cancelReason === "" ? null : (
            <span className="run-telemetry-detail">
              <span className="run-telemetry-label">Cancel reason</span>
              <span className="run-telemetry-value">{task.cancelReason}</span>
            </span>
          )}
        </div>
      ) : null}
    </section>
  );
}
