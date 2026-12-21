import type { ReactNode } from "react";

export function EmptyState({ children }: { children: ReactNode }) {
  return <div role="status" className="hub-empty-hint">{children}</div>;
}
