/**
 * Notification Toast stack for mutation results (copy, rotate, revoke).
 *
 * The queue itself lives in `useToasts`; this surface only announces what the
 * workspace just did and lets the operator dismiss it early.
 */

import { X } from "lucide-react";
import { createPortal } from "react-dom";
import type { ToastItem } from "../state/useToasts";

export interface ToastStackProps {
  readonly toasts: readonly ToastItem[];
  readonly onDismiss: (id: string) => void;
  readonly onPause?: (id: string) => void;
  readonly onResume?: (id: string) => void;
}

export function ToastStack({ toasts, onDismiss, onPause, onResume }: ToastStackProps) {
  if (toasts.length === 0) {
    return null;
  }

  // Modal dialogs hide the workspace root from assistive technology.
  return createPortal(
    <div className="toast-stack" role="region" aria-label="Notifications" aria-live="polite">
      {toasts.map((toast) => (
        <div
          className="toast"
          data-tone={toast.tone ?? "neutral"}
          data-leaving={toast.leaving ? "true" : undefined}
          role={toast.tone === "error" ? "alert" : "status"}
          key={toast.id}
          onMouseEnter={() => onPause?.(toast.id)}
          onMouseLeave={(event) => {
            if (!event.currentTarget.matches(":focus-within")) onResume?.(toast.id);
          }}
          onFocus={() => onPause?.(toast.id)}
          onBlur={(event) => {
            if (!event.currentTarget.matches(":hover")) onResume?.(toast.id);
          }}
        >
          <span className="toast-message">{toast.message}</span>
          {toast.count && toast.count > 1 ? <span className="tabular">×{toast.count}</span> : null}
          {toast.action && (
            <button
              type="button"
              className="toast-action"
              onClick={() => {
                toast.action?.onAction();
                onDismiss(toast.id);
              }}
            >
              {toast.action.label}
            </button>
          )}
          <button
            type="button"
            className="toast-dismiss"
            aria-label={`Dismiss notification: ${toast.message}`}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => onDismiss(toast.id)}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      ))}
    </div>,
    document.body,
  );
}
