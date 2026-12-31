import { useState } from "react";
import { ChartColumn, Clock3, Activity, ChartLine, Redo2, Table2, RefreshCw } from "lucide-react";
import type { HubClient } from "../../api/client";
import { formatTimestamp } from "../../format";
import { IconButton } from "../../shared/ui/Button";
import { PanelHeader } from "../../shared/ui/PanelLayout";
import { SelectionLine } from "../../shared/ui/SelectionLine";
import { duration, navigate, percent } from "./Comparison";
import { Capacity, Efficiency, Rework, Rounds, WallTime } from "./MetricsViews";
import { useMetrics, type Sample } from "./useMetrics";
import "./metrics.css";
import "./records.css";

const tabs = [["Wall time", Clock3], ["Rounds", ChartLine], ["Rework", Redo2], ["Efficiency", Table2], ["Capacity", Activity]] as const;

export default function MetricsWorkbench({ client, stale, ...source }: Sample & { client?: HubClient | null; stale: boolean }) {
  const [tab, setTab] = useState<string>(tabs[0][0]);
  const { model, usage, capacity, messages, partial, analyzed, loaded, missing, loading, truncated, refresh } = useMetrics(client, source);
  const measured = model.measuredRounds;
  const pending = loading && (missing == null || usage === undefined || messages === undefined);
  return <>
    <PanelHeader actions={<>
      {loading && !pending && <span role="status" className="text-muted text-xs">Refreshing…</span>}
      <IconButton label="Refresh metrics" title="Refresh metrics"
        disabled={loading || !client} onClick={refresh}><RefreshCw size={15} className={loading ? "spin" : undefined} aria-hidden /></IconButton>
    </>}>
      <div className="bench-nav"><ChartColumn size={17} aria-hidden /><h1>Metrics</h1><span>{source.spaceId}</span></div>
    </PanelHeader>
    <div role="tablist" aria-label="Metrics views" className="metrics-tabs bench-modes" onKeyDown={e => navigate(e, "button")}>
      {tabs.map(([name, Icon], i) => <button type="button" role="tab" id={`metrics-view-${i}`} key={name}
        aria-selected={tab === name} aria-controls="metrics-panel" tabIndex={tab === name ? 0 : -1}
        onFocus={() => setTab(name)} onClick={() => setTab(name)}>
        <span><Icon size={15} aria-hidden />{name}</span>
      </button>)}
      <SelectionLine value={tab} />
    </div>
    <div className="metrics-body" id="metrics-panel" role="tabpanel" tabIndex={0}
      aria-labelledby={`metrics-view-${tabs.findIndex(([name]) => name === tab)}`}>
      {stale && <p role="status">Stale snapshot · Hub disconnected. Worker state may have changed.</p>}
      <p className="metrics-scope">{partial ? `Partial · ${analyzed} sampled from ${loaded} loaded` : `${analyzed} sampled`} · newest Space tasks by creation{truncated && " · workspace truncated"}
        {usage === null && " · Space usage unavailable"}</p>
      {usage && <p className="metrics-scope">Space totals · {usage.tasks.total} tasks · {usage.rounds.total} rounds
        {" · "}{usage.rounds.durationMs.median == null ? "—" : duration(usage.rounds.durationMs.median)} round P50
        {" · "}{percent(usage.tokens.cacheHitRate)} cache hit · {formatTimestamp(usage.generatedAtMs)}</p>}
      {pending && (
        <div role="status" className="flex flex-col gap-3 py-4">
          <span className="visually-hidden">Loading task timings, rounds and receipts…</span>
          <span className="skeleton-line" data-width="30%" />
          <span className="skeleton-line" data-width="68%" />
          <span className="skeleton-line" data-width="58%" />
          <span className="skeleton-line" data-width="45%" />
        </div>
      )}
      {!loading && (!!missing || measured < model.expectedRounds) && <p role="status">Partial reads · {missing ?? "—"} task details unavailable · {measured}/{model.expectedRounds} settled rounds loaded.</p>}
      {tab === "Capacity" ? <Capacity capacity={capacity} truncated={truncated} /> : !pending && <>
        {!analyzed && <p role="status">{partial || stale ? "No sampled tasks available." : "No tasks in this Space."}</p>}
        {!!analyzed && tab === "Wall time" && <WallTime model={model} />}
        {!!analyzed && tab === "Rounds" && <Rounds model={model} />}
        {tab === "Rework" && <Rework model={model} messages={messages?.messages.length} more={!!messages?.nextCursor} />}
        {!!analyzed && tab === "Efficiency" && <Efficiency model={model} />}
      </>}
    </div>
  </>;
}
