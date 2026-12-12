import { MoreHorizontal } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import type { ReactNode, RefObject } from "react";
import { useEscapeLayer } from "../../state/useEscapeLayer";

export function DetailActionMenu({ label, triggerRef, children }: {
  readonly label: string;
  readonly triggerRef?: RefObject<HTMLButtonElement | null>;
  readonly children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const close = () => {
    setOpen(false);
    trigger.current?.focus();
  };
  useEscapeLayer(open, close);
  useEffect(() => {
    if (!open) return;
    root.current?.querySelector<HTMLElement>('[role="menuitem"]:not(:disabled)')?.focus();
    const outside = (event: PointerEvent) => {
      if (event.target instanceof Node && !root.current?.contains(event.target)) setOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, [open]);

  return <div className="activity-overflow" ref={root}
    onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false); }}>
    <button ref={(node) => {
      trigger.current = node;
      if (triggerRef !== undefined) triggerRef.current = node;
    }} type="button" aria-label={label} title={label} aria-haspopup="menu"
      aria-expanded={open} aria-controls={open ? menuId : undefined}
      className="activity-util-btn activity-util-icon"
      onClick={() => setOpen(!open)} onKeyDown={event => {
        if (event.key === "ArrowDown") { event.preventDefault(); setOpen(true); }
      }}><MoreHorizontal size={14} aria-hidden="true" /></button>
    {open && <div role="menu" id={menuId} aria-label={label}
      className="activity-overflow-menu"
      onClick={event => { if (event.target instanceof Element && event.target.closest('[role="menuitem"]')) close(); }}
      onKeyDown={event => {
        if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        const items = Array.from(event.currentTarget.querySelectorAll<HTMLElement>('[role="menuitem"]:not(:disabled)'));
        const current = items.indexOf(document.activeElement as HTMLElement);
        const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 :
          (current + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
        items[next]?.focus();
      }}>{children}</div>}
  </div>;
}
