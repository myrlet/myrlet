/**
 * Notification Toast stack for mutation results (copy, rotate, revoke).
 *
 * The queue itself lives in `useToasts`; this surface only announces what the
 * workspace just did and lets the operator dismiss it early.
 */

export interface ToastItem {
  readonly id: string;
  readonly message: string;
  readonly tone?: "neutral" | "error";
  readonly leaving?: boolean;
}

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

  return (
    <div className="toast-stack" role="region" aria-label="Notifications" aria-live="polite">
      {toasts.map((toast) => (
        <div
          className="toast"
          data-tone={toast.tone ?? "neutral"}
          data-leaving={toast.leaving ? "true" : undefined}
          role={toast.tone === "error" ? "alert" : "status"}
          key={toast.id}
          onMouseEnter={() => onPause?.(toast.id)}
          onMouseLeave={() => onResume?.(toast.id)}
          onFocus={() => onPause?.(toast.id)}
          onBlur={() => onResume?.(toast.id)}
        >
          <span className="toast-message">{toast.message}</span>
          <button
            type="button"
            className="toast-dismiss"
            aria-label={`Dismiss notification: ${toast.message}`}
            onClick={() => onDismiss(toast.id)}
          >
            <span aria-hidden="true">✕</span>
          </button>
        </div>
      ))}
    </div>
  );
}
