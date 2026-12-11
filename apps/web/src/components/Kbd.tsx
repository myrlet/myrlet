import type { ReactNode } from "react";

export function Kbd({ children, decorative }: { readonly children: ReactNode; readonly decorative?: boolean }) {
  return <kbd className="kbd mono" aria-hidden={decorative || undefined}>{children}</kbd>;
}
