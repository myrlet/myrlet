import "./settings-dialog.css";
import { useRef, type ReactNode, type RefObject } from "react";
import { RefreshCw, X } from "lucide-react";
import { Button, IconButton } from "./Button";
import { Dialog } from "./Dialog";

export function SettingsDialog({ label, description, icon, meta, wide, onRefresh, busy, onClose,
  initialFocus, returnFocus, closeRef, error, children, compact }: {
  label: string;
  description?: ReactNode;
  icon?: ReactNode;
  meta?: ReactNode;
  onRefresh: () => void;
  busy: boolean;
  onClose: () => void;
  initialFocus?: RefObject<HTMLElement | null>;
  returnFocus?: RefObject<HTMLElement | null>;
  closeRef?: RefObject<HTMLButtonElement | null>;
  error?: string | null;
  children: ReactNode;
  wide?: boolean;
  compact?: boolean;
}) {
  const fallback = useRef<HTMLButtonElement>(null);
  const close = closeRef ?? fallback;
  return (
    <Dialog label={label} onClose={onClose} initialFocus={initialFocus ?? close} returnFocus={returnFocus}
      className={wide ? `dialog-panel settings-dialog${compact ? " settings-compact" : ""}` : "dialog-panel"}>
      <header className="dialog-header">
        {icon}
        <div className="dialog-heading">
          <div className="flex flex-wrap items-center gap-x-2">
            <h2 className="dialog-title">{label}</h2>
            {meta}
          </div>
          {description && <p className="dialog-description">{description}</p>}
        </div>
        <IconButton label={`Refresh ${label}`} title="Refresh" onClick={onRefresh} disabled={busy}>
          <RefreshCw size={15} className={busy ? "spin" : undefined} aria-hidden />
        </IconButton>
        <IconButton ref={close} label={`Close ${label}`} title="Close (Esc)" onClick={onClose}><X size={16} aria-hidden /></IconButton>
      </header>
      {error && <div className="px-4 pt-2">
        <div className="alert alert-error flex items-center justify-between gap-2" role="alert">
          <span>{error}</span>
          <Button size="sm" onClick={onRefresh} disabled={busy}>Retry</Button>
        </div>
      </div>}
      {children}
    </Dialog>
  );
}

export function PropertyList({ items }: { items: ReadonlyArray<readonly [string, ReactNode]> }) {
  return <dl className="property-list">
    {items.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}
  </dl>;
}
