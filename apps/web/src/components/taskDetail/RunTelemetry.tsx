/**
 * Activity's run telemetry: one non-wrapping summary line (`Executor · Tokens ·
 * Slot`) and a `Details` overlay for the rest (Duration, Model, Harness session
 * ID, Claimed At, token breakdown, Outcome, Cancel).
 *
 * The overlay is positioned out of flow and is opened on demand, so the Activity
 * list never changes height when the reader inspects the run. It is a labelled
 * `role="dialog"` layer: focus moves into it, Escape or the close button
 * dismisses it, and focus returns to the `Details` trigger.
 *
 * Every value is a Hub fact; a missing claim or run record is stated in one
 * sentence instead of empty rows, and an unfinished duration stays `—`. The Hub
 * records no separate run identifier, so nothing invents one: the Harness
 * session ID is the only run-scoped identity and it stays labelled as such.
 */

import { useEffect, useState } from "react";
import { ChevronDown, X } from "lucide-react";

import type { RunEndOutcome, TaskRecord, TokenUsage } from "../../api/types";
import { tokenCount } from "../../model/triage";
import { Popover, PopoverClose } from "../../shared/ui/Popover";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { CANCEL_STATE_LABELS, RUN_END_OUTCOME_LABELS, formatDuration, formatTimestamp } from "../../format";

/* --------------------------------------------------------------------- */
/* Run telemetry                                                          */
/* --------------------------------------------------------------------- */

const NUMBER_FMT = new Intl.NumberFormat("en-US");

const COMPACT = new Intl.NumberFormat("en-US", {
  notation: "compact",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

function TokenBar({ usage }: { usage: TokenUsage }) {
  const active = [
    { label: "Input", value: usage.inputTokens ?? 0, color: "var(--usage-input)" },
    { label: "Output", value: usage.outputTokens ?? 0, color: "var(--usage-output)" },
    { label: "Reasoning", value: usage.reasoningTokens ?? 0, color: "var(--usage-reasoning)" },
  ].filter(({ value }) => value > 0);
  const cache = [
    { label: "Cache read", value: usage.cacheReadTokens ?? 0, color: "" },
    { label: "Cache write", value: usage.cacheWriteTokens ?? 0, color: "" },
  ].filter(({ value }) => value > 0);
  if (!active.length && !cache.length) return null;
  return (
    <div className="usage-composition" aria-label="Token composition">
      {!!active.length && (
        <div className="usage-bar" aria-hidden="true">
          {active.map(({ label, value, color }) => (
            <span key={label} style={{ flexGrow: value, background: color }} />
          ))}
        </div>
      )}
      <dl className="grid grid-cols-[1fr_auto] gap-y-1 tabular-nums">
        {[...active, ...cache].map(({ label, value, color }) => (
          <div key={label} className="contents">
            <dt>
              {color && <i style={{ background: color }} />}
              {label}
            </dt>
            <dd className="text-right font-mono text-ink" title={NUMBER_FMT.format(value)}>
              {(color || value < 1000 ? NUMBER_FMT : COMPACT).format(value)}
            </dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

export function RunTelemetry({ task }: { readonly task: TaskRecord }) {
  const run = task.run;
  const executorKind = run?.executorKind ?? task.executorKind ?? null;

  const isLiveRunning = task.status === "dispatched" && run?.startedAtMs != null && run.endedAtMs == null;
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    if (!isLiveRunning) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, [isLiveRunning, task.id]);

  if (run === null && task.claimedWorkerId === null) {
    return null;
  }

  const duration =
    isLiveRunning && run.startedAtMs != null
      ? formatDuration(run.startedAtMs, nowMs)
      : run === null
        ? "—"
        : formatDuration(run.startedAtMs, run.endedAtMs);

  // One non-wrapping line: the identity and the compact counters. Duration and
  // the long identifiers stay in the overlay, so the bar never wraps and the
  // Activity list never moves when Details opens.
  const tokens = tokenCount(run?.usage);
  const facts = [
    ...(tokens ? [{ label: "Tokens", value: `${NUMBER_FMT.format(tokens)} tok` }] : []),
    ...(task.slotId ? [{ label: "Slot", value: task.slotId }] : []),
  ];

  // The final native turn's ending, observed by the Harness's adapter. Absent is unknown and
  // stays unshown: it is never a success or failure verdict for the Task or its Deliverable.
  const endOutcome = run?.endOutcome ?? null;
  const endFact: { label: string; value: string; tone?: RunEndOutcome } | null =
    endOutcome === null ? null : { label: "Outcome", value: RUN_END_OUTCOME_LABELS[endOutcome], tone: endOutcome };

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
            <span className="run-telemetry-value tabular">{fact.value}</span>
          </span>
        ))}
        <span className="header-spacer" />
        <Popover
          label="Run details"
          className="run-telemetry-popover w-[360px] font-ui"
          trigger={
            <button type="button" className="run-telemetry-toggle">
              Details
              <ChevronDown size={12} aria-hidden />
            </button>
          }
        >
          <div className="run-telemetry-popover-head">
            <span className="run-telemetry-popover-title">Run details</span>
            <PopoverClose
              type="button"
              className="run-telemetry-close"
              aria-label="Close run details"
              title="Close run details"
            >
              <X size={12} strokeWidth={1.75} aria-hidden="true" />
            </PopoverClose>
          </div>
          {run?.usage && <TokenBar usage={run.usage} />}
          <div className="run-telemetry-popover-grid">
            <span className="run-telemetry-detail">
              <span className="run-telemetry-label">Slot</span>
              <span className="run-telemetry-value">{task.slotId ?? "—"}</span>
            </span>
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
            <span className="run-telemetry-detail run-telemetry-session">
              <span className="run-telemetry-label">Harness session ID</span>
              <span className="run-telemetry-value mono">
                {run?.sessionId ?? <span className="cell-empty">— (not emitted)</span>}
              </span>
            </span>
            <span className="run-telemetry-detail">
              <span className="run-telemetry-label">Claimed at</span>
              <span className="run-telemetry-value mono">
                {task.claimedAtMs === null ? (
                  <span className="cell-empty">—</span>
                ) : (
                  formatTimestamp(task.claimedAtMs)
                )}
              </span>
            </span>
            {endFact === null ? null : (
              <span
                className="run-telemetry-detail run-telemetry-end"
                data-tone={endFact.tone}
                title="How the final native Harness turn ended; not a Task success verdict"
              >
                <span className="run-telemetry-label">{endFact.label}</span>
                <span className="run-telemetry-value run-telemetry-end-value">{endFact.value}</span>
              </span>
            )}
            {task.cancelState == null && task.status !== "cancelled" ? null : (
              <span className="run-telemetry-detail">
                <span className="run-telemetry-label">Cancel</span>
                <span className="run-telemetry-value">
                  {task.cancelState == null ? "Answer not recorded" : CANCEL_STATE_LABELS[task.cancelState]}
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
        </Popover>
      </div>
    </section>
  );
}
