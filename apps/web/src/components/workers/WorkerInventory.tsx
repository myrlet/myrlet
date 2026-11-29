import { Terminal } from "lucide-react";

import type { ExecutorKind } from "../../api/types";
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

export function HarnessGlyph({kind}: {readonly kind: ExecutorKind}) {
  const mark = HARNESS_MARKS[kind];
  return mark
    ? <img className="worker-brand-mark" data-kind={kind} alt="" width="20" height="20" src={mark} />
    : <Terminal className="worker-harness-mark" data-kind="process" size={20} aria-hidden="true" />;
}

export function HarnessLabel({ kind, executorId }: {
  readonly kind: ExecutorKind;
  readonly executorId?: string;
}) {
  return (
    <span className="worker-harness-label" title={executorId}>
      <span className="worker-harness-icon" aria-hidden="true">
        <HarnessGlyph kind={kind}/>
      </span>
      <span className="worker-harness-name">{harnessName(kind)}</span>
    </span>
  );
}
