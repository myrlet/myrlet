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
  readonly tone?: "canvas" | "elevated" | "flat";
  readonly className?: string;
  readonly children: ReactNode;
}) {
  const toneClass =
    tone === "flat"
      ? "bg-transparent p-0 border-0 rounded-none"
      : tone === "elevated"
        ? "bg-surface p-3 rounded-lg border border-subtle"
        : "bg-canvas p-4 rounded-lg border border-subtle";
  return (
    <section
      className={`ui-surface-card flex min-w-0 flex-col gap-2 ${toneClass} ${className}`.trim()}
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
