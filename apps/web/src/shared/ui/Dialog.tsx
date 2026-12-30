import { Dialog as Base } from "@base-ui/react/dialog";
import { useRef, useState, type KeyboardEventHandler, type ReactNode, type RefObject } from "react";

export const DialogClose = Base.Close;

interface Props {
  children: ReactNode;
  label: string;
  onClose: () => void;
  className?: string;
  workbench?: boolean;
  nestedBackdrop?: boolean;
  /** Keyboard-first surfaces such as the finder should be immediate. */
  instant?: boolean;
  initialFocus?: RefObject<HTMLElement | null>;
  returnFocus?: RefObject<HTMLElement | null>;
  resolveFinalFocus?: () => HTMLElement | null;
  onKeyDown?: KeyboardEventHandler<HTMLDivElement>;
}

/** Base UI owns dismissal, nested focus scopes, inert background and scroll locking. */
export function Dialog({
  children,
  label,
  onClose,
  className = "dialog-panel",
  workbench,
  nestedBackdrop,
  instant,
  initialFocus,
  returnFocus,
  resolveFinalFocus,
  onKeyDown,
}: Props) {
  const [closing, setClosing] = useState(false);
  const panel = useRef<HTMLDivElement>(null);
  const opener = useRef(
    document.activeElement instanceof HTMLElement && document.activeElement !== document.body
      ? document.activeElement
      : null,
  );
  const animate = useRef(!instant && !opener.current?.matches(":focus-visible"));
  return (
    <Base.Root
      open={!closing}
      onOpenChange={(open, details) => {
        if (open || closing) return;
        // A keyboard dismissal must release the focus scope before the next Tab.
        const keyboard = details.reason === "escape-key" || (details.reason === "close-press" && details.event.detail === 0);
        if (!keyboard && workbench && animate.current && window.matchMedia?.("(prefers-reduced-motion: no-preference)").matches) {
          setClosing(true);
        } else onClose();
      }}
      onOpenChangeComplete={open => {
        if (!open && closing) onClose();
      }}
    >
      <Base.Portal>
        <Base.Backdrop
          forceRender={nestedBackdrop}
          data-dialog-shade={animate.current || undefined}
          className={`fixed inset-0 z-workbench ${nestedBackdrop ? "" : "backdrop-blur-[2px]"} ${workbench || nestedBackdrop ? "bg-black/30 dark:bg-black/55" : "bg-black/50"}`}
        />
        <Base.Popup
          ref={panel}
          data-dialog-enter={animate.current || undefined}
          aria-label={label}
          aria-modal="true"
          initialFocus={initialFocus ?? panel}
          finalFocus={() => {
            // A shortcut can originate anywhere on the canvas. A dismissed
            // menu item or replaced task card needs its stable fallback instead.
            const resolved = resolveFinalFocus?.();
            if (resolved?.isConnected) return resolved;
            const source = opener.current;
            if (source?.isConnected && source.checkVisibility?.() !== false &&
                !source.closest('[role="menu"]') && !source.matches(":disabled")) {
              return source;
            }
            return returnFocus?.current ?? true;
          }}
          onKeyDown={onKeyDown}
          className={`fixed inset-0 z-workbench m-auto min-w-0 bg-surface text-ink outline-none ${workbench ? "bench-dialog border border-line" : "ui-dialog"} ${className}`}
        >
          {children}
        </Base.Popup>
      </Base.Portal>
    </Base.Root>
  );
}
