/**
 * The `?` keyboard Shortcuts sheet — read-only.
 *
 * Every entry here exists in `useWorkspaceShortcuts`; there are no Task write
 * entry points to list because this UI never creates or mutates Tasks.
 */

import { Kbd } from "./Kbd";
import { useId, useRef } from "react";
import type { RefObject } from "react";
import { X } from "lucide-react";

import { useEscapeLayer } from "../state/useEscapeLayer";
import { useModalFocus } from "../state/useModalFocus";

const SHORTCUTS: readonly { readonly keys: string; readonly label: string }[] = [
  { keys: "⌘K / Ctrl+K", label: "Open or close the Task finder" },
  { keys: "F", label: "Fit the Canvas to the current view" },
  { keys: "Shift+F", label: "Center the selected Task on the Canvas" },
  { keys: "0", label: "Reset Canvas zoom to 100%" },
  { keys: "↑ / ↓", label: "Move selection in the Task finder" },
  { keys: "Enter", label: "Locate the selected Task on the Canvas" },
  { keys: "Shift+Enter", label: "Open Task detail directly from the finder" },
  { keys: "Esc", label: "Close the active overlay, or clear the selection" },
  { keys: "?", label: "Show this shortcut sheet" },
];

export interface ShortcutsModalProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

export function ShortcutsModal({ open, onClose, returnFocusRef }: ShortcutsModalProps) {
  const titleId = useId();
  const closeRef = useRef<HTMLButtonElement | null>(null);
  /* One shared modal contract: focus enters the sheet, Tab stays inside it,
     Escape closes only this layer, and focus returns to the opener. */
  const { panelRef, onKeyDown } = useModalFocus<HTMLDivElement>({
    open,
    initialFocusRef: closeRef,
    fallbackRef: returnFocusRef,
  });
  useEscapeLayer(open, onClose);

  if (!open) {
    return null;
  }

  return (
    <div
      className="backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <div
        ref={panelRef}
        className="dialog-panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <div className="dialog-header">
          <div className="dialog-heading">
            <h2 className="dialog-title" id={titleId}>
              Keyboard shortcuts
            </h2>
            <p className="dialog-description">
              Keyboard shortcuts available in the current view.
            </p>
          </div>
          <button
            type="button"
            ref={closeRef}
            className="icon-button"
            aria-label="Close keyboard shortcuts"
            onClick={onClose}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>

        <div className="dialog-body">
          <dl className="shortcut-list">
            {SHORTCUTS.map((shortcut) => (
              <div className="shortcut-row" key={shortcut.keys}>
                <dt>
                  <Kbd>{shortcut.keys}</Kbd>
                </dt>
                <dd>{shortcut.label}</dd>
              </div>
            ))}
          </dl>
        </div>
      </div>
    </div>
  );
}
