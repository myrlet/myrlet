import { IconButton } from "../shared/ui/Button";
import { Kbd } from "./Kbd";
import { useRef } from "react";
import type { RefObject } from "react";
import { X } from "lucide-react";

import { Dialog } from "../shared/ui/Dialog";

const SHORTCUTS = [
  ["Workspace", [
    ["⌘K / Ctrl+K", "Toggle task search"],
    ["1 / 2", "Switch Topology / List"],
    ["Esc", "Close overlay or clear selection"],
    ["?", "Show shortcuts"],
  ]],
  ["Topology", [
    ["F", "Fit canvas"],
    ["Shift+F", "Center selected task"],
    ["0", "Reset zoom to 100%"],
  ]],
  ["Finder & History", [
    ["↑ / ↓", "Select a result"],
    ["Enter", "Open result"],
    ["Shift+Enter", "Locate from finder"],
  ]],
  ["Workbench & Activity", [
    ["J / K", "Next / previous task"],
    ["← / →", "Switch tabs or rounds"],
    ["Home / End", "First / last tab or round"],
    ["/", "Focus activity search"],
  ]],
  ["Documents, Inbox & Chat", [
    ["⌘S / Ctrl+S", "Save document"],
    ["⌘↵ / Ctrl+Enter", "Save prompt, answer decision, or send message"],
    ["1–9", "Select inbox decision option"],
  ]],
] as const;

export interface ShortcutsModalProps {
  readonly open: boolean;
  readonly nested?: boolean;
  readonly onClose: () => void;
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

export function ShortcutsModal({ open, nested, onClose, returnFocusRef }: ShortcutsModalProps) {
  const closeRef = useRef<HTMLButtonElement | null>(null);
  /* One shared modal contract: focus enters the sheet, Tab stays inside it,
     Escape closes only this layer, and focus returns to the opener. */

  if (!open) {
    return null;
  }

  return (
    <Dialog instant nestedBackdrop={nested} label="Keyboard shortcuts" onClose={onClose} initialFocus={closeRef} returnFocus={returnFocusRef}>
      <div className="dialog-header items-center">
        <h2 className="dialog-heading dialog-title">Keyboard shortcuts</h2>
        <IconButton ref={closeRef}  label="Close keyboard shortcuts" onClick={onClose}>
          <X size={16} aria-hidden="true" />
        </IconButton>
      </div>
      <div className="dialog-body shortcut-list">
        {SHORTCUTS.map(([group, entries]) => (
          <section key={group}>
            <h3>{group}</h3>
            <dl>
              {entries.map(([keys, label]) => (
                <div className="shortcut-row" key={keys}>
                  <dt>{label}</dt>
                  <dd>{keys.split(" / ").map(key => <Kbd key={key}>{key}</Kbd>)}</dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </div>
    </Dialog>
  );
}
