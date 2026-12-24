import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { TaskPresentation } from "../../model/taskPresentation";
import { Tooltip } from "../../shared/ui/Tooltip";
import { ModelGlyph, modelFamily } from "../workers/ModelGlyph";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";

function isSameVendorRuntime(executorKind: string, runModel: string): boolean {
  const family = modelFamily(runModel);
  return (
    (executorKind === "claude" && family === "claude") ||
    (executorKind === "codex" && family === "openai")
  );
}

/** A card keeps the runtime pair together, separate from the assigned Worker. */
export function CardRuntime({ model }: { model: TaskPresentation }) {
  const { executorKind, executorPreferred, runModel } = model;
  if (!executorKind) return <ModelGlyph model={runModel} />;
  const name = harnessName(executorKind);
  const label = `${executorPreferred ? "Preferred harness" : "Harness"} · ${name}`;
  const trimmedModel = runModel?.trim() ?? "";
  const paired = !executorPreferred && !!trimmedModel;
  const sameVendor = paired && isSameVendorRuntime(executorKind, trimmedModel);
  const harness = (
    <span className="triage-executor" role="img" aria-label={sameVendor ? `${label} · Model · ${trimmedModel}` : label} title={paired ? undefined : label}>
      {executorPreferred && <span className="triage-preference">Pref</span>}
      <HarnessGlyph kind={executorKind} />
      {!paired && <span className="triage-harness-name" aria-hidden><span>{name}</span></span>}
    </span>
  );
  return (
    <Tooltip label={<span className="runtime-key"><span>{executorPreferred ? "Preferred harness" : "Harness"}</span><strong>{name}</strong>
      {paired && <><span>Model</span><strong>{trimmedModel}</strong></>}</span>}>
      <span className="card-runtime" data-harness={executorKind} data-same-vendor={sameVendor || undefined}>
        {paired && !sameVendor ? <>
          <span className="card-runtime-reveal">{harness}</span>
          <ModelGlyph model={trimmedModel} />
          <span className="card-runtime-dock" aria-hidden />
        </> : harness}
      </span>
    </Tooltip>
  );
}

export function CapabilityDiff({ model }: { model: TaskPresentation }) {
  return (
    <span className="triage-caps">
      {model.missingCapabilities.map(name => (
        <span key={name} className="triage-chip" data-missing title={`Missing capability · ${name}`}>
          <X size={12} aria-hidden />
          <span className="truncate">{name}</span>
        </span>
      ))}
    </span>
  );
}

export function PriorityMark({ priority }: Pick<TaskPresentation, "priority">) {
  if (priority !== "high" && priority !== "low") return null;
  return (
    <span className="task-priority" data-priority={priority} title={`${priority} claim priority`}>
      {priority === "high" ? "↑ High" : "↓ Low"}
    </span>
  );
}

export function CardCopy({ id, handle }: { id: string; handle?: string | null }) {
  const [feedback, setFeedback] = useState("");
  const timer = useRef<number>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  return (
    <Tooltip label={handle ? `@${handle} · Copy Task ID · ${id}` : `Copy Task ID · ${id}`}>
      <button
        type="button"
        className="card-reference mono"
        data-long={(handle && handle.length > 12) || undefined}
        aria-label="Copy ID"
        onPointerDown={event => event.stopPropagation()}
        onClick={async (event) => {
          event.stopPropagation();
          try {
            await navigator.clipboard.writeText(id);
            setFeedback("Copied");
          } catch {
            setFeedback("Failed");
          }
          clearTimeout(timer.current);
          timer.current = window.setTimeout(() => setFeedback(""), 1200);
        }}
      >
        <span className={handle ? "triage-handle" : undefined} aria-live="polite">
          {feedback || (handle ? `@${handle}` : `#${id.slice(-6)}`)}
        </span>
      </button>
    </Tooltip>
  );
}
