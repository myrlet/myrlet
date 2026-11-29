import type { WorkerDetail } from "../../api/types";
import type { ReviewedConfig } from "../../state/useWorkerConfigReview";
import { capabilityChanges } from "./workerCapabilities";
import { slotDiff } from "./slotDiff";
import "../../styles/config-review.css";

interface ConfigReviewProps {
  readonly reviewed: ReviewedConfig | null;
  readonly appliedDetail: WorkerDetail | null;
  readonly loading: boolean;
}

export function ConfigReview({ reviewed, appliedDetail, loading }: ConfigReviewProps) {
  if (!reviewed || !appliedDetail) {
    return <p className="detail-empty">{loading ? "Loading the report…" : "No report loaded for review."}</p>;
  }
  const appliedSlots = appliedDetail.appliedConfig?.slots ?? [];
  const labels = capabilityChanges(appliedSlots, reviewed.config.slots);
  const applied = new Map(appliedSlots.map((slot) => [slot.slotId, slot]));
  const reported = new Map(reviewed.config.slots.map((slot) => [slot.slotId, slot]));
  const diffs = [...new Set([...reported.keys(), ...applied.keys()])]
    .map((id) => ({ id, ...slotDiff(applied.get(id), reported.get(id)) }))
    .filter(({ fields }) => fields.length > 0);
  const counts = ["Changed", "Added", "Removed"].flatMap((kind) => {
    const count = diffs.filter((diff) => diff.kind === kind).length;
    return count ? [`${count} ${kind.toLowerCase()}`] : [];
  });

  return (
    <div className="worker-config-review">
      <p className="review-revisions">
        <span>{appliedDetail.appliedRevision === null ? "No applied revision" : `Applied rev ${appliedDetail.appliedRevision}`}</span>
        <span aria-hidden="true">→</span><strong>Reported rev {reviewed.revision}</strong>
      </p>
      {diffs.length > 0 && <p className="review-scope">
        {diffs.length} {diffs.length === 1 ? "Slot change" : "Slot changes"} · {counts.join(" · ")}
      </p>}
      {labels.length > 0 && (
        <section className="review-slot" aria-label="Capability changes">
          <h5>Capabilities</h5>
          <ul className="review-label-changes">{labels.map(({ name, kind }) => (
            <li key={name}><span>{kind}</span> {name}</li>
          ))}</ul>
        </section>
      )}
      {!diffs.length && !labels.length && <p className="review-scope">No configuration changes.</p>}
      {diffs.map(({ id, kind, fields }) => (
        <section key={id} className="review-slot" aria-label={`${kind} Slot ${id}`}>
          <h5><code>{id}</code><span data-kind={kind}>{kind}</span></h5>
          <dl>{fields.map(({ label, items }) => (
            <div className="review-field" key={label}>
              <dt>{label}</dt>
              <dd><ul>{items.map(({ kind: change, name, before, after }, index) => (
                <li className="review-change" data-change={change} key={index}>
                  {change !== "Changed" && <span className="review-sign" aria-hidden="true">{change === "Added" ? "+" : "−"}</span>}
                  <span className="visually-hidden">{change} </span>
                  <span>
                    {name && <strong>{name} </strong>}
                    {name && change !== "Changed" && (before || after) && <span className="review-qualifier">· </span>}
                    {before && <span className="review-before">{before}</span>}
                    {change === "Changed" && <><span aria-hidden="true"> → </span><span className="visually-hidden"> to </span></>}
                    {after && <span>{after}</span>}
                  </span>
                </li>
              ))}</ul></dd>
            </div>
          ))}</dl>
        </section>
      ))}
    </div>
  );
}
