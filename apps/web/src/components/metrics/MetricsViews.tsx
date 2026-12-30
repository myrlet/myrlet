import type { SnapshotTaskSummary, TaskStatus } from "../../api/types";
import { taskStateMeta } from "../../format";
import type { capacitySnapshot, metricsModel } from "../../model/metricsModel";
import { TaskStatusIcon } from "../StatusBadge";
import { WallPlot } from "./WallPlot";
import { Comparison, count, duration, milliseconds, percent } from "./Comparison";

type Metrics = { model: ReturnType<typeof metricsModel> };
const active = { label: "Active", format: duration, ink: "input" };
const uncached = { label: "Uncached", ink: "output" };
const id = (task: SnapshotTaskSummary) => <code>{task.id}</code>;

function Stack({ queue, active, wait, total }: { queue: number; active: number; wait: number; total: number }) {
  if (!total) return null;
  const width = (v: number) => `${100 * v / total}%`;
  return <svg aria-hidden className="metrics-stack" width="100%" height="12">
    <rect width={width(queue)} height="12" fill="var(--status-queued-fg)" />
    <rect x={width(queue)} width={width(active)} height="12" fill="var(--metric-input)" />
    <rect x={width(queue + active)} width={width(wait)} height="12" fill="var(--metric-cache)" />
    {[25, 50, 75].map(x => <line key={x} x1={`${x}%`} x2={`${x}%`} y2="12" stroke="var(--border-subtle)" />)}
    {queue > 0 && active + wait > 0 && <rect x={width(queue)} width="1" height="12" fill="var(--bg-surface)" shapeRendering="crispEdges" />}
    {active > 0 && wait > 0 && <rect x={width(queue + active)} width="1" height="12" fill="var(--bg-surface)" shapeRendering="crispEdges" />}
  </svg>;
}

export function WallTime({ model }: Metrics) {
  const all = model.wall[0];
  const longest = Math.max(...all.rows.map(r => r.wall));
  if (!all.rows.length) return <p role="status">{model.finished ? "No valid claim and finish timings available." : "No finished tasks in this sample."}</p>;
  return <>
    <h2>Time to finish</h2>
    <p>{all.rows.length} of {model.finished} finished tasks with valid timing. Queue includes any time held before claim. Wait includes startup, round gaps and closing.</p>
    <div className="metrics-legend">
      <span>Queue {percent(all.total ? all.queue / all.total : null)}</span>
      <span>Active {percent(all.total ? all.active / all.total : null)}</span>
      <span>Post-claim wait {percent(all.total ? all.wait / all.total : null)}</span>
    </div>
    <Comparison label="Role · wall share" columns={[{ label: "Queue", format: duration }, { ...active, ink: undefined },
      { label: "Wait", format: duration }, { label: "Wall", format: duration }]}
      rows={model.wall.map(row => ({ name: row.label, note: `n=${row.rows.length}`, values: row.p50,
        strip: <Stack {...row} />,
        facts: [["Queue", milliseconds(row.queue)], ["Active", milliseconds(row.active)], ["Wait", milliseconds(row.wait)],
          ["Total wall", milliseconds(row.total)], ["Wait share", percent(row.total ? row.wait / row.total : null)]],
        records: () => <><p>Longest post-claim wait first · Queue / Active / Wait</p>
          {row.rows.map(t => <div key={t.task.id}>{id(t.task)}<Stack {...t} total={longest} />
            <span>{milliseconds(t.queue)} / {milliseconds(t.active)} / {milliseconds(t.wait)}</span></div>)}</>,
      }))}>
      <p>Bars divide cumulative wall time. Columns show independent P50 values, not additive stages.</p>
      <WallPlot rows={all.rows} />
    </Comparison>
  </>;
}

export function Rounds({ model }: Metrics) {
  const measured = model.measuredRounds;
  if (!measured) return <p role="status">{model.expectedRounds ? "Round histories unavailable." : "No settled rounds in this sample."}</p>;
  return <>
    <h2>Round escalation</h2>
    <p>{measured} of {model.expectedRounds} settled rounds. Medians by declared role, including ongoing sessions. R4+ pools all later rounds, not task averages.</p>
    <Comparison label="Role · round" columns={[uncached, { label: "Cache read", ink: "cache" }, active]}
      rows={model.rounds.map(r => ({ name: `${r.label} · ${r.bucket}`, note: `n=${r.pool.length}`,
        values: [r.uncached, r.cache, r.active],
        facts: [["Input + output", count(r.uncached)], ["Reported", `${r.usageN}/${r.pool.length}`],
          ["Cache read", count(r.cache)], ["Cache samples", `${r.cacheN}/${r.pool.length}`], ["Active", milliseconds(r.active)]],
        records: r.pool.length > 0 && (() => r.pool.map(t => <div className="metrics-round" key={`${t.task.id}:${t.number}`}>
          {id(t.task)}<span>R{t.number}</span>
          <span>{count(t.uncached)} uncached · {count(t.cache ?? null)} cache · {milliseconds(t.active)}</span></div>)),
      }))}>
      <p>Uncached = input + output. Cache reads measure repeated token reads, not context length. Columns scale independently.</p>
    </Comparison>
  </>;
}

function Outcome({ state, tasks }: { state: TaskStatus; tasks: SnapshotTaskSummary[] }) {
  return <div className="metrics-outcome"><TaskStatusIcon status={state} size={16} /> {taskStateMeta(state).label} <b>{tasks.length}</b>
    {tasks.length > 0 && <span>{tasks.map(t => t.id).join(", ")}</span>}</div>;
}

export function Rework({ model, messages, more }: Metrics & { messages?: number; more: boolean }) {
  const receipts = model.deliveries?.reduce((sum, [, list]) => sum + list.length, 0);
  const groups = [model.clean, model.whole, model.incremental];
  return <>
    <h2>Rework & handoffs</h2>
    <p>Finished dev and dev-codex tasks only. Round count is a proxy, not a defect verdict. Other roles, including standing reviews, are excluded.</p>
    {model.whole.total ? <Comparison label="Share of development" columns={[{ label: "Active", format: percent, ink: "input" },
      { ...uncached, format: percent }]}
      rows={groups.map((g, i) => ({ name: ["1–2 rounds · clean", "3+ rounds · whole tasks", "R3+ only · incremental"][i],
        note: `${g.count}/${g.total} ${i === 2 ? "rounds" : "tasks"}`, values: [g.active, g.uncached],
        facts: [["Active share", percent(g.active)], ["Uncached share", percent(g.uncached)],
          ["Usage samples", `${g.usageN}/${g.usageTotal}`], ["Unit", i === 2 ? "Reported rounds" : "Complete tasks"]] }))}>
      <p>Whole-task usage requires every round. Incremental usage compares reported rounds only. Loaded {model.incremental.total} of {model.devRounds} settled rounds.</p>
    </Comparison> : <p>No identified development tasks with finished rounds in this sample.</p>}
    <h3>Other terminal outcomes · all sampled roles</h3>
    <Outcome state="failed" tasks={model.failed} /><Outcome state="cancelled" tasks={model.cancelled} />
    <h3>Handoff receipts</h3>
    {messages == null ? <p>Space messages unavailable.</p> : <>
      <p>{receipts} targets in the latest {messages} Space messages{more && " · older messages not loaded"}. Inbox is a handoff, not a failure.</p>
      {!!receipts && <Comparison label="Outcome" columns={[{ label: "Targets", ink: "output" }]}
        rows={model.deliveries!.map(([name, list]) => ({ name: name.replaceAll("_", " "), note: `n=${list.length}`,
          values: [list.length], facts: [["Targets", list.length], ["Share", percent(list.length / receipts)]],
          records: () => list.map((d, i) => <div key={i}><code>{d.target}</code><span>{d.outcome}</span></div>),
        }))} />}
    </>}
  </>;
}

export function Efficiency({ model }: Metrics) {
  if (!model.finished) return <p role="status">No finished tasks in this sample.</p>;
  return <>
    <h2>Role efficiency</h2>
    <p>Finished tasks · P50 active time and rounds. Uncached = mean input + output per task with complete pairs.</p>
    <Comparison label="Declared role" columns={[active, { label: "Rounds" }, uncached,
      { label: "Cache hit", format: percent, ink: "cache" }]}
      rows={model.units.map(r => ({ name: r.label, note: `n=${r.tasks.length}`, values: [r.active, r.rounds, r.uncached, r.hit],
        facts: [["Active P50", milliseconds(r.active)], ["Rounds P50", count(r.rounds)], ["Uncached/task", count(r.uncached)],
          ["Complete usage", `n=${r.usageN}`], ["Cache hit", percent(r.hit)], ["Paired cache", `n=${r.cacheN}`]],
        records: () => r.tasks.map(t => <div key={t.id}>{id(t)}<span>{duration(t.rounds.activeMs)} · {t.rounds.observed} {t.rounds.observed === 1 ? "round" : "rounds"}</span></div>),
      }))}>
      <p>Cache hit = cache reads / (input + cache reads), across complete pairs. Finished means closed, not accepted.</p>
    </Comparison>
  </>;
}

export function Capacity({ capacity, truncated }: { capacity: ReturnType<typeof capacitySnapshot>; truncated?: boolean }) {
  const { rows, running, idle, free, other, queued, counted } = capacity;
  return <>
    <h2>Capacity snapshot</h2>
    <p>Global inventory · {counted} of {rows.length} workers online, admitting claims and reconciled. Idle still holds a slot. Free slots may not match queued work.</p>
    <div className="metrics-summary">
      <span>Running <b>{count(running)}</b></span><span>Idle <b>{count(idle)}</b></span>
      <span>Other held <b>{count(other)}</b></span><span>Free <b>{count(free)}</b></span>
      <span>Space queued <b>{truncated ? "≥" : ""}{queued}</b></span>
    </div>
    {rows.length ? <Comparison label="Worker · used / slots" columns={[{ label: "Running" }, { label: "Idle" }, { label: "Other" }, { label: "Free" }]}
      rows={rows.map(w => ({ id: w.workerId, name: w.label, note: `${w.used}/${count(w.slots)} · ${w.state}`,
        values: w.free == null ? [null, null, null, null] : [w.running, w.idle, w.other, w.free],
        strip: w.cells && <svg aria-hidden width={w.cells.length * 11} height="11">
          {w.cells.map((status, i) => <g key={i} transform={`translate(${11 * i},0)`}>
            {!status ? <rect x=".5" y=".5" width="8" height="10" rx="2" fill="none" stroke="var(--text-muted)" /> :
              status === "idle" ? <path d="M1 0h3v11H1zM6 0h3v11H6z" fill="var(--metric-cache)" /> :
              <rect width="9" height="11" rx="2" fill={status === "running" ? "var(--metric-input)" : "var(--text-secondary)"} />}
          </g>)}
        </svg>,
        facts: [["Worker", w.workerId], ["Reported claims", w.used], ["Inventory", count(w.slots)], ["Free", count(w.free)]],
      }))} /> : <p>No Worker inventory available.</p>}
  </>;
}
