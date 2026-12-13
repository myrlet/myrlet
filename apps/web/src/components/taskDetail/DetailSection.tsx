import type { ReactNode } from "react";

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
}

export function DetailSection({ title, label = title, className = "", actions, meta, children, dataHistorical }: DetailSectionProps) {
  const heading = <h3 className="detail-section-title">{title}</h3>;
  const body = <>
    {meta && <div className="detail-section-meta">{meta}</div>}
    {children}
  </>;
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
