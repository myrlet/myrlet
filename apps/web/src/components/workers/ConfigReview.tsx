import type { SlotInventory, WorkerDetail } from "../../api/types";
import { CAPABILITY_STATE_LABELS } from "../../format";
import type { ReviewedConfig } from "../../state/useWorkerConfigReview";
import { harnessName } from "./WorkerInventory";
import "../../styles/config-review.css";

interface ConfigReviewProps {
  readonly reviewed: ReviewedConfig | null;
  readonly appliedDetail: WorkerDetail | null;
  readonly loading: boolean;
}

function fields(slot: SlotInventory) {
  return [
    { name: "Status", values: [slot.enabled ? "Enabled" : "Disabled"] },
    // The first configured executor is the default when a Task omits executorId.
    { name: "Harnesses", values: slot.executors.map(({ id, kind }) => `${id} (${harnessName(kind)})`) },
    { name: "Capabilities", values: slot.capabilities.map(({ name, state }) => `${name} · ${CAPABILITY_STATE_LABELS[state]}`).sort() },
    { name: "Roles", values: [...slot.roles].sort() },
    { name: "Advisory capacity", values: [slot.advisoryCapacity?.toString() ?? "Unknown"] },
  ];
}

function slotDiff(applied: SlotInventory | undefined, reported: SlotInventory | undefined) {
  const before = applied && fields(applied);
  const after = reported && fields(reported);
  const changes = (after ?? before ?? []).flatMap(({ name }, index) => {
    const oldValues = before?.[index].values;
    const newValues = after?.[index].values;
    if (oldValues && newValues && oldValues.length === newValues.length &&
        oldValues.every((value, i) => value === newValues[i])) return [];
    return [{ name, before: oldValues, after: newValues }];
  });
  return { kind: !applied ? "Added" : !reported ? "Removed" : "Changed", changes };
}

export function ConfigReview({ reviewed, appliedDetail, loading }: ConfigReviewProps) {
  if (!reviewed || !appliedDetail) {
    return <p className="detail-empty">{loading ? "Loading the report…" : "No report loaded for review."}</p>;
  }
  const applied = new Map(appliedDetail.appliedConfig?.slots.map((slot) => [slot.slotId, slot]));
  const reported = new Map(reviewed.config.slots.map((slot) => [slot.slotId, slot]));
  const diffs = [...new Set([...reported.keys(), ...applied.keys()])]
    .map((id) => ({ id, ...slotDiff(applied.get(id), reported.get(id)) }))
    .filter(({ changes }) => changes.length > 0);
  const counts = ["Changed", "Added", "Removed"].flatMap((kind) => {
    const count = diffs.filter((diff) => diff.kind === kind).length;
    return count ? [`${count} ${kind.toLowerCase()}`] : [];
  });

  return (
    <div className="worker-config-review">
      <h4>Configuration review</h4>
      <p className="review-revisions">
        <span>{appliedDetail.appliedRevision === null ? "No applied revision" : `Applied rev ${appliedDetail.appliedRevision}`}</span>
        <span aria-hidden="true">→</span><strong>Reported rev {reviewed.revision}</strong>
      </p>
      <p className="review-scope">{diffs.length
        ? `Applying affects ${diffs.length} ${diffs.length === 1 ? "Slot" : "Slots"} · ${counts.join(" · ")}`
        : "No Slot fields changed."}</p>
      {diffs.map(({ id, kind, changes }) => (
        <section key={id} className="review-slot" aria-label={`${kind} Slot ${id}`}>
          <h5><code>{id}</code><span data-kind={kind}>{kind}</span></h5>
          <dl>{changes.map(({ name, before, after }) => (
            <div className="review-field" key={name}>
              <dt>{name}</dt>
              <dd>
                {before && <div><small>Applied</small>{before.join(", ") || "Not configured"}</div>}
                {after && <div><small>Reported</small>{after.join(", ") || "Not configured"}</div>}
              </dd>
            </div>
          ))}</dl>
        </section>
      ))}
    </div>
  );
}
