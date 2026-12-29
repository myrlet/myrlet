import { Terminal } from "lucide-react";

import type { ExecutorKind } from "../../api/types";
import { EXECUTOR_KIND_LABELS } from "../../format";
import claude from "../../assets/harness-icons/claude-code-color.svg";
import codex from "../../assets/harness-icons/codex-color.svg";

const HARNESS_MARKS: Partial<Record<ExecutorKind, string>> = { claude, codex };

export function harnessName(kind: ExecutorKind): string {
  return kind === "process" ? "Local process" : EXECUTOR_KIND_LABELS[kind];
}

export function HarnessGlyph({ kind }: { readonly kind: ExecutorKind }) {
  const mark = HARNESS_MARKS[kind];
  if (mark) {
    return <img className="worker-brand-mark" data-kind={kind} alt="" width="20" height="20" src={mark} />;
  }
  if (kind === "pi") {
    return <span className="worker-brand-mark pi-brand-mark" data-kind={kind} aria-hidden="true" />;
  }
  return <Terminal className="worker-harness-mark" data-kind={kind} size={20} aria-hidden="true" />;
}
