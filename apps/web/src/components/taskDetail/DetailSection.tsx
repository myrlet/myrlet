/**
 * One shared Overview section: a semantic heading, then optional meta and
 * actions, then the section body.
 *
 * Every real Overview section (Hub result, Harness summary, Artifacts,
 * Execution plan, Task instructions, Relations, Routing) renders through this
 * component so titles, rhythm, and heading semantics stay identical. A section
 * that is itself a collapsible uses the native `<details>`/`<summary>` pair, so
 * it keeps keyboard and assistive-technology behavior; the heading stays inside
 * the summary.
 */

import type { ReactNode, SyntheticEvent } from "react";
import { ChevronRight } from "lucide-react";

import "./DetailSection.css";

export interface DetailSectionDisclosure {
  readonly expanded: boolean;
  readonly onToggle: (event: SyntheticEvent<HTMLDetailsElement>) => void;
  /** Quiet inline hint inside the summary, e.g. the routing preview. */
  readonly preview?: ReactNode;
}

export interface DetailSectionProps {
  readonly title: string;
  /** Accessible section name; defaults to the visible title. */
  readonly label?: string;
  readonly className?: string;
  readonly actions?: ReactNode;
  /** Secondary facts rendered under the heading: recorded time, counts, notes. */
  readonly meta?: ReactNode;
  readonly children?: ReactNode;
  /** Adds `data-historical` for the Execution plan's terminal-task styling. */
  readonly dataHistorical?: boolean;
  readonly disclosure?: DetailSectionDisclosure;
}

export function DetailSection({ title, label = title, className = "", actions, meta, children, dataHistorical, disclosure }: DetailSectionProps) {
  const heading = <h3 className="detail-section-title">{title}</h3>;
  const body = <>
    {meta && <div className="detail-section-meta">{meta}</div>}
    {children}
  </>;
  if (disclosure) return (
    <details className={`detail-section detail-section-disclosure ${className}`} open={disclosure.expanded} onToggle={disclosure.onToggle}>
      <summary className="detail-section-summary">
        <ChevronRight className="detail-section-chevron" size={13} aria-hidden="true" />
        {heading}
        {disclosure.preview && <span className="detail-section-preview">{disclosure.preview}</span>}
      </summary>
      {body}
    </details>
  );
  return (
    <section className={`detail-section ${className}`} aria-label={label} data-historical={dataHistorical || undefined}>
      <div className="detail-section-head">
        {heading}
        {actions && <div className="detail-section-actions">{actions}</div>}
      </div>
      {body}
    </section>
  );
}
