import { Terminal } from "lucide-react";

import type { ExecutorKind, SlotInventory } from "../../api/types";
import claude from "../../assets/harness-icons/claude-code-color.svg";
import codex from "../../assets/harness-icons/codex-color.svg";
import pi from "../../assets/harness-icons/pi.svg";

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
        </li>
      ))}
    </ul>
  );
}
