import type { ReactNode } from "react";

export function SurfaceCard({
  label,
  title,
  tone = "canvas",
  className = "",
  children,
}: {
  readonly label?: string;
  readonly title?: ReactNode;
  readonly tone?: "canvas" | "elevated";
  readonly className?: string;
  readonly children: ReactNode;
}) {
  const toneClass =
    tone === "elevated"
      ? "bg-surface p-3"
      : "bg-canvas p-4";
  return (
    <section
      className={`ui-surface-card flex min-w-0 flex-col gap-2 rounded-lg border border-subtle ${toneClass} ${className}`.trim()}
      data-tone={tone}
      aria-label={label}
    >
      {title != null && (
        <h4 className="ui-surface-card-title m-0 text-[11px] font-semibold uppercase tracking-[0.03em] text-muted">
          {title}
        </h4>
      )}
      {children}
    </section>
  );
}

export interface KeyValueItem {
  readonly label: string;
  readonly value: ReactNode;
  readonly title?: string;
  readonly mono?: boolean;
  readonly className?: string;
}

export function KeyValueList({ items }: { readonly items: readonly KeyValueItem[] }) {
  if (!items.length) return null;
  return (
    <dl className="ui-kv-list m-0 grid grid-cols-1 gap-1 text-xs tabular">
      {items.map(({ label, value, title, mono, className }) => (
        <div
          key={label}
          className={`flex min-w-0 flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5 ${className ?? ""}`.trim()}
        >
          <dt className="flex-initial text-muted">{label}</dt>
          <dd
            className={`m-0 min-w-0 flex-1 break-words text-end text-ink ${mono ? "mono" : ""}`.trim()}
            title={title}
          >
            {value}
          </dd>
        </div>
      ))}
    </dl>
  );
}
