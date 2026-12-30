import "./settings-dialog.css";
import { createContext, useContext, useRef, useSyncExternalStore, type ReactNode, type RefObject } from "react";
import { RefreshCw, X } from "lucide-react";
import { Button, IconButton } from "./Button";
import { useInlineConfirmation } from "./useInlineConfirmation";
import { Dialog } from "./Dialog";

export interface SettingsNavItem {
  readonly id: string;
  readonly label: string;
  readonly group: "This Browser" | "Spaces & Work" | "Hub Configuration";
  readonly icon: ReactNode;
}

export interface SettingsWorkbenchNavValue {
  readonly activeId: string;
  readonly items: readonly SettingsNavItem[];
  readonly onSelect: (id: string) => void;
}

export const SettingsWorkbenchNavContext = createContext<SettingsWorkbenchNavValue | null>(null);

const narrowSettings = typeof window !== "undefined" && window.matchMedia?.("(max-width: 768px)");
function subscribeWidth(update: () => void) {
  if (!narrowSettings) return () => {};
  narrowSettings.addEventListener("change", update);
  return () => narrowSettings.removeEventListener("change", update);
}

// Sections and their entity lists remount on handoff. Reveal the selection without moving focus.
export function revealSettingsSelection(node: HTMLButtonElement | null) {
  if (!node) return;
  const reveal = () => node.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  reveal();
  // Entity lists can stack above their details on narrow screens.
  const rail = node.closest("nav, aside");
  if (!rail || typeof ResizeObserver === "undefined") return;
  const observer = new ResizeObserver(reveal);
  observer.observe(rail);
  return () => observer.disconnect();
}

export function useSettingsDraft(dirty: boolean) {
  const discard = useInlineConfirmation<{ leave: () => void }>();
  function beforeLeave(leave: () => void) {
    if (!dirty) return leave();
    const trigger = document.activeElement;
    discard.open({ leave }, trigger instanceof HTMLElement ? trigger : null);
  }
  const confirmation = discard.value && (
    <div className="settings-row-confirm settings-confirm" role="alertdialog" aria-label="Discard unsaved changes"
      onKeyDown={discard.onKeyDown}>
      <p>Discard unsaved changes?</p>
      <Button size="sm" ref={discard.cancelRef} onClick={discard.cancel}>Keep editing</Button>
      <Button size="sm" variant="danger" onClick={() => {
        discard.value?.leave();
        discard.close();
      }}>Discard</Button>
    </div>
  );
  return { beforeLeave, confirmation };
}

export function SettingsDialog({ label, description, icon, meta, wide, onRefresh, busy, onClose,
  initialFocus, returnFocus, closeRef, error, children, compact, beforeLeave = leave => leave() }: {
  label: string;
  description?: ReactNode;
  icon?: ReactNode;
  meta?: ReactNode;
  onRefresh?: () => void;
  busy?: boolean;
  onClose: () => void;
  initialFocus?: RefObject<HTMLElement | null>;
  returnFocus?: RefObject<HTMLElement | null>;
  closeRef?: RefObject<HTMLButtonElement | null>;
  error?: string | null;
  children: ReactNode;
  wide?: boolean;
  compact?: boolean;
  /** Dismissal and switching sections both unmount the current pane. */
  beforeLeave?: (leave: () => void) => void;
}) {
  const fallback = useRef<HTMLButtonElement>(null);
  const close = closeRef ?? fallback;
  const nav = useContext(SettingsWorkbenchNavContext);
  const requestClose = () => beforeLeave(onClose);
  const narrow = useSyncExternalStore(subscribeWidth, () => !!narrowSettings && narrowSettings.matches);
  function switchTo(id: string) {
    if (nav && nav.activeId !== id) beforeLeave(() => nav.onSelect(id));
  }
  const useWorkbench = nav !== null;
  const groups = useWorkbench
    ? (["This Browser", "Spaces & Work", "Hub Configuration"] as const)
        .map((group) => ({ group, items: nav.items.filter((item) => item.group === group) }))
        .filter((entry) => entry.items.length > 0)
    : [];

  const mainContent = (
    <div className="settings-workbench-pane">
      <header className="dialog-header">
        <div className="flex min-w-0 flex-wrap items-center gap-x-2">
          {icon}
          <h2 className="dialog-title">{label}</h2>
          {meta}
        </div>
        {onRefresh && <IconButton label={`Refresh ${label}`} title="Refresh" onClick={onRefresh} disabled={busy}>
          <RefreshCw size={15} className={busy ? "spin" : undefined} aria-hidden />
        </IconButton>}
        <IconButton ref={close} label={`Close ${label}`} title="Close (Esc)" onClick={requestClose}><X size={16} aria-hidden /></IconButton>
        {description && <p className="dialog-description">{description}</p>}
      </header>
      {error && <div className="px-4 pt-2">
        <div className="alert alert-error flex items-center justify-between gap-2" role="alert">
          <span>{error}</span>
          {onRefresh && <Button size="sm" onClick={onRefresh} disabled={busy}>Retry</Button>}
        </div>
      </div>}
      {children}
    </div>
  );

  return (
    <Dialog label={label} onClose={requestClose} initialFocus={initialFocus ?? close} returnFocus={returnFocus}
      className={useWorkbench
        ? "dialog-panel settings-dialog settings-workbench"
        : wide
          ? `dialog-panel settings-dialog${compact ? " settings-compact" : ""}`
          : "dialog-panel"}>
      {useWorkbench ? (
        <div className="settings-workbench-layout">
          <nav className="settings-workbench-nav" aria-label="Settings sections">
            {narrow ? (
              <label>Settings
                <select aria-label="Settings section" value={nav.activeId} onChange={event => switchTo(event.target.value)}>
                  {groups.map(({ group, items }) => <optgroup key={group} label={group}>
                    {items.map(item => <option key={item.id} value={item.id}>{item.label}</option>)}
                  </optgroup>)}
                </select>
              </label>
            ) : groups.map(({ group, items }) => (
              <div key={group} className="settings-workbench-group" role="group" aria-label={group}>
                <div className="settings-workbench-group-label">{group}</div>
                {items.map((item) => (
                  <button
                    key={item.id}
                    ref={nav.activeId === item.id ? revealSettingsSelection : undefined}
                    type="button"
                    className="settings-workbench-nav-item"
                    aria-current={nav.activeId === item.id ? "page" : undefined}
                    onClick={() => switchTo(item.id)}
                  >
                    {item.icon}
                    <span>{item.label}</span>
                  </button>
                ))}
              </div>
            ))}
          </nav>
          {mainContent}
        </div>
      ) : (
        mainContent
      )}
    </Dialog>
  );
}

export function PropertyList({ items }: { items: ReadonlyArray<readonly [string, ReactNode]> }) {
  return <dl className="property-list">
    {items.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}
  </dl>;
}
