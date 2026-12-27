import { useCallback, useEffect, useRef, useState } from "react";

export interface ToastAction {
  readonly label: string;
  readonly onAction: () => void;
}

export interface ToastItem {
  readonly id: string;
  readonly message: string;
  readonly tone?: "neutral" | "error";
  readonly action?: ToastAction;
  readonly leaving?: boolean;
  readonly count?: number;
}

const TOAST_TIMEOUT_MS = 3_800;
const ERROR_TOAST_TIMEOUT_MS = 10_000;
const TOAST_EXIT_MS = 110;

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

interface ToastTimerEntry {
  timer: number | null;
  remainingMs: number;
  startedAtMs: number;
}

export function useToasts(active = true) {
  const [announced] = useState(() => new Set<string>());
  const [toasts, setToasts] = useState<readonly ToastItem[]>([]);
  const timersRef = useRef<Map<string, ToastTimerEntry>>(new Map());

  const clearEntry = useCallback((id: string) => {
    const entry = timersRef.current.get(id);
    if (entry?.timer != null) {
      window.clearTimeout(entry.timer);
    }
    timersRef.current.delete(id);
  }, []);

  const removeToast = useCallback(
    (id: string) => {
      clearEntry(id);
      setToasts((current) => current.filter((toast) => toast.id !== id));
    },
    [clearEntry],
  );

  const dismissToast = useCallback(
    (id: string) => {
      clearEntry(id);
      if (prefersReducedMotion()) {
        setToasts((current) => current.filter((toast) => toast.id !== id));
        return;
      }
      setToasts((current) =>
        current.map((toast) => (toast.id === id ? { ...toast, leaving: true } : toast)),
      );
      const timer = window.setTimeout(() => removeToast(id), TOAST_EXIT_MS);
      timersRef.current.set(id, {
        timer,
        remainingMs: 0,
        startedAtMs: Date.now(),
      });
    },
    [clearEntry, removeToast],
  );

  const schedule = useCallback(
    (id: string, delayMs: number) => {
      const existing = timersRef.current.get(id);
      if (existing?.timer != null) {
        window.clearTimeout(existing.timer);
      }
      const timer = window.setTimeout(() => {
        dismissToast(id);
      }, Math.max(0, delayMs));
      timersRef.current.set(id, {
        timer,
        remainingMs: Math.max(0, delayMs),
        startedAtMs: Date.now(),
      });
    },
    [dismissToast],
  );

  const pauseToast = useCallback((id: string) => {
    const entry = timersRef.current.get(id);
    if (!entry || entry.timer === null || entry.remainingMs === 0) return;
    window.clearTimeout(entry.timer);
    const elapsed = Date.now() - entry.startedAtMs;
    entry.timer = null;
    entry.remainingMs = Math.max(400, entry.remainingMs - elapsed);
  }, []);

  const resumeToast = useCallback(
    (id: string) => {
      const entry = timersRef.current.get(id);
      if (!entry || entry.timer !== null) return;
      schedule(id, entry.remainingMs);
    },
    [schedule],
  );

  const notify = useCallback(
    (message: string, tone: "neutral" | "error" = "neutral", action?: ToastAction, occurrenceId?: string) => {
      // Same-text stream alerts can point at different messages. Routine feedback still counts repeats.
      const id = occurrenceId ? `event:${occurrenceId}` : `${tone}:${message}`;
      const lifetime = tone === "error" ? ERROR_TOAST_TIMEOUT_MS : TOAST_TIMEOUT_MS;
      const entry = timersRef.current.get(id);
      if (entry?.timer === null) entry.remainingMs = lifetime;
      else schedule(id, lifetime);
      setToasts((current) => {
        const previous = current.find((toast) => toast.id === id);
        const count = previous && !previous.leaving ? (previous.count ?? 1) + 1 : 1;
        return [{ id, message, tone, action, count }, ...current.filter((toast) => toast.id !== id)];
      });
    },
    [schedule],
  );

  // The queue stays mounted above the workspace, including StrictMode's
  // initial effect replay. End its lifetime on sign-out or session loss.
  useEffect(() => {
    if (!active) {
      announced.clear();
      setToasts(current => current.length ? [] : current);
    }
    return () => {
      for (const entry of timersRef.current.values()) {
        if (entry.timer !== null) window.clearTimeout(entry.timer);
      }
      timersRef.current.clear();
    };
  }, [active, announced]);

  return { toasts, dismissToast, pauseToast, resumeToast, notify, announced };
}
