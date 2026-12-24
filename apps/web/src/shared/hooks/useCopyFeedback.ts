import { useCallback, useEffect, useRef, useState } from "react";

const DEFAULT_FEEDBACK_MS = 1200;

/** Consistent transient "Copied" feedback across workbenches and inspectors. */
export function useCopyFeedback(durationMs = DEFAULT_FEEDBACK_MS) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | undefined>(undefined);

  useEffect(() => () => window.clearTimeout(timerRef.current), []);

  const flash = useCallback(() => {
    setCopied(true);
    window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => setCopied(false), durationMs);
  }, [durationMs]);

  return { copied, flash };
}
