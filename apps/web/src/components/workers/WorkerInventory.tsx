import { Terminal } from "lucide-react";
import { useId, useState } from "react";

import type { CapabilityEntry, ExecutorKind, SlotInventory } from "../../api/types";
import claude from "../../assets/harness-icons/claude-code-color.svg";
import codex from "../../assets/harness-icons/codex-color.svg";
import pi from "../../assets/harness-icons/pi.svg";
import { CAPABILITY_STATE_LABELS } from "../../format";

const HARNESS_LABELS: Record<ExecutorKind, string> = {
  claude: "Claude Code",
  codex: "Codex",
  pi: "Pi",
  process: "Local process",
};

const HARNESS_MARKS: Partial<Record<ExecutorKind, string>> = { claude, codex, pi };

export function harnessName(kind: ExecutorKind): string {
  return HARNESS_LABELS[kind] ?? kind;
}

export function HarnessLabel({ kind, executorId }: {
  readonly kind: ExecutorKind;
  readonly executorId?: string;
}) {
  const mark = HARNESS_MARKS[kind];
  return (
    <span className="worker-harness-label" title={executorId}>
      <span className="worker-harness-icon" aria-hidden="true">
        {mark ? <img src={mark} alt="" className="worker-harness-mark" data-kind={kind} width="16" height="16" />
          : <Terminal className="worker-harness-mark" data-kind="process" size={16} />}
      </span>
      <span className="worker-harness-name">{harnessName(kind)}</span>
    </span>
  );
}

export function CapabilityDiagnostic({ capability, slots }: {
  readonly capability: CapabilityEntry;
  readonly slots: readonly SlotInventory[];
}) {
  const affected = slots.filter((slot) => slot.capabilities.some((entry) =>
    entry.name === capability.name && entry.state === capability.state));
  return <div className="worker-capability-diagnostic">
    <strong>{capability.name} · {CAPABILITY_STATE_LABELS[capability.state]}</strong>
    <p>Applied Slots: {affected.map((slot) => slot.slotId).join(", ")}</p>
    <p>These Slots cannot match Tasks that require {capability.name} while this state is applied.</p>
  </div>;
}

function CapabilityChips({ capabilities, slots }: {
  readonly capabilities: readonly CapabilityEntry[];
  readonly slots: readonly SlotInventory[];
}) {
  const [selected, setSelected] = useState<string | null>(null);
  const diagnosticId = useId();
  const current = capabilities.find((item) => item.name === selected && item.state !== "available");
  return <div className="worker-slot-capabilities" aria-label="Configured capabilities">
    {capabilities.map((item) => item.state === "available" ? (
      <span className="capability-chip" key={item.name} data-state={item.state}>
        {item.name}<span className="visually-hidden"> available</span>
      </span>
    ) : (
      <button type="button" className="capability-chip" data-state={item.state} key={item.name}
        aria-expanded={item.name === current?.name} aria-controls={diagnosticId}
        onClick={() => setSelected(item.name === selected ? null : item.name)}>
        {item.name} <span className="capability-state">{CAPABILITY_STATE_LABELS[item.state]}</span>
      </button>
    ))}
    <div className="worker-chip-diagnostic" id={diagnosticId} hidden={!current}>
      {current && <CapabilityDiagnostic capability={current} slots={slots} />}
    </div>
  </div>;
}

/**
 * Compact Slot ledger for the desktop dock.
 *
 * Each row carries two lines: the Slot identity with its configured harness
 * friendly names, then the per-Slot capability states. Non-available states
 * are spelled out instead of relying on the state dot alone.
 */
export function SlotLedger({
  slots,
  caption,
}: {
  readonly slots: readonly SlotInventory[];
  /** Accessible name for this ledger; every caller states what the Slots are. */
  readonly caption: string;
}) {
  if (slots.length === 0) {
    return <p className="detail-empty">No Slots reported yet.</p>;
  }
  return (
    <ul className="worker-slot-list" aria-label={caption}>
      {slots.map((slot) => (
        <li
          className="worker-slot-line"
          key={slot.slotId}
          data-slot-id={slot.slotId}
          data-enabled={slot.enabled}
        >
          <span className="worker-slot-label">
            {slot.slotId}
            {!slot.enabled && <span className="worker-slot-disabled">Disabled</span>}
          </span>
          <span className="worker-slot-harnesses">
            {slot.executors.length === 0 ? "No Harness configured" : slot.executors.map((executor) => (
              <HarnessLabel key={executor.id} kind={executor.kind} executorId={executor.id} />
            ))}
          </span>
          {slot.capabilities.length > 0 && (
            <CapabilityChips
              capabilities={slot.capabilities}
              slots={slots}
            />
          )}
        </li>
      ))}
    </ul>
  );
}
