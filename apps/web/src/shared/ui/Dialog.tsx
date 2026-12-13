import { Dialog as Base } from "@base-ui/react/dialog";
import { useRef, type KeyboardEventHandler, type ReactNode, type RefObject } from "react";

interface Props {
  children: ReactNode;
  label: string;
  onClose: () => void;
  className?: string;
  fullscreen?: boolean;
  initialFocus?: RefObject<HTMLElement | null>;
  returnFocus?: RefObject<HTMLElement | null>;
  onKeyDown?: KeyboardEventHandler<HTMLDivElement>;
}

/** Base UI owns dismissal, nested focus scopes, inert background and scroll locking. */
export function Dialog({
  children,
  label,
  onClose,
  className = "dialog-panel",
  fullscreen,
  initialFocus,
  returnFocus,
  onKeyDown,
}: Props) {
  const panel = useRef<HTMLDivElement>(null);
  const opener = useRef(
    document.activeElement instanceof HTMLElement && document.activeElement !== document.body
      ? document.activeElement
      : null,
  );
  return (
    <Base.Root
      open
      disablePointerDismissal={fullscreen}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <Base.Portal>
        <Base.Backdrop className="fixed inset-0 z-workbench bg-black/50 backdrop-blur-[2px]" />
        <Base.Popup
          ref={panel}
          aria-label={label}
          aria-modal="true"
          initialFocus={initialFocus ?? panel}
          finalFocus={() =>
            fullscreen && opener.current?.isConnected ? opener.current : (returnFocus?.current ?? true)
          }
          onKeyDown={onKeyDown}
          className={`fixed inset-0 z-workbench m-auto min-w-0 bg-surface text-ink outline-none ${fullscreen ? "h-dvh w-screen" : "h-fit max-w-[calc(100vw-24px)]"} ${className}`}
        >
          {children}
        </Base.Popup>
      </Base.Portal>
    </Base.Root>
  );
}
