import "./report-outline.css";
import { ArrowUp, List } from "lucide-react";
import { useRef, useState, type RefObject } from "react";
import { DropdownMenu, MenuItem } from "../../shared/ui/DropdownMenu";

/** Read the current heading only when opening the outline. The reading pane
 * scrolls on desktop and shares the split's scrollport on narrow screens. */
function currentHeading(trigger: HTMLElement, headings: readonly HTMLElement[], documentReader?: HTMLElement | null) {
  const reader = documentReader ?? trigger.closest<HTMLElement>(".bench-reader");
  const header = trigger.closest(".detail-section-head");
  if (!reader) return -1;
  const port = getComputedStyle(reader).overflowY === "visible" ? reader.closest(".bench-split") : reader;
  if (port && port.scrollTop > 0 && port.scrollTop + port.clientHeight >= port.scrollHeight - 1) {
    return headings.length - 1;
  }
  const edge = (header?.getBoundingClientRect().bottom ?? reader.getBoundingClientRect().top) + 32;
  const next = headings.findIndex(heading => heading.getBoundingClientRect().top > edge);
  return (next < 0 ? headings.length : next) - 1;
}

/** Only rendered Markdown headings participate. The outline never represents Rounds. */
export function ResultSections({ headings, documentReader }: {
  headings: readonly HTMLElement[];
  documentReader?: RefObject<HTMLElement | null>;
}) {
  const label = documentReader ? "Document outline" : "Result outline";
  const trigger = useRef<HTMLButtonElement>(null);
  const target = useRef<HTMLElement | null>(null);
  const [current, setCurrent] = useState(-1);
  const activeItem = useRef<HTMLElement>(null);

  function jump(element: HTMLElement | null) {
    if (!element?.isConnected) return;
    target.current = element;
  }

  return (
    <DropdownMenu label={label} className="report-outline"
      onOpenChange={open => {
        if (open && trigger.current) {
          target.current = null;
          setCurrent(currentHeading(trigger.current, headings, documentReader?.current));
        }
      }}
      finalFocus={() => !target.current?.isConnected}
      onOpenChangeComplete={open => {
        if (open) {
          const item = activeItem.current;
          const menu = item?.parentElement;
          // Reveal the current section without moving the report or displacing
          // a keyboard selection that already has focus inside the menu.
          if (item && menu && !menu.querySelector('[role="menuitem"]:focus')) {
            menu.scrollTop = item.offsetTop - (menu.clientHeight - item.offsetHeight) / 2;
          }
          return;
        }
        // Wait for the popup to release focus before moving the reading pane.
        const element = target.current;
        if (!element?.isConnected) return;
        element.tabIndex = -1;
        element.focus({ preventScroll: true });
        element.scrollIntoView({ block: "start" });
      }}
      trigger={<button ref={trigger} type="button" className="bench-copy report-outline-trigger"
        aria-label={label} title={label}>
        <List size={16} aria-hidden />
      </button>}
    >
      <MenuItem className="report-outline-item report-top" onClick={() =>
        jump(documentReader?.current?.querySelector<HTMLElement>(".result-markdown") ??
          trigger.current?.closest<HTMLElement>(".bench-outputs") ?? null)}>
        <ArrowUp size={14} aria-hidden />{documentReader ? "Top of document" : "Top of deliverables"}
      </MenuItem>
      {headings.map((heading, index) => (
        <MenuItem className="report-outline-item" key={index} ref={current === index ? activeItem : undefined}
          aria-current={current === index ? "location" : undefined}
          onClick={() => jump(heading)}>
          <span title={heading.textContent ?? undefined}>{heading.textContent}</span>
        </MenuItem>
      ))}
    </DropdownMenu>
  );
}
