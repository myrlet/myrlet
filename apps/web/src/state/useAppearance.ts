/**
 * Appearance preference for the Myrlet Web UI.
 *
 * Owns the only persisted UI preference (`localStorage["myrlet.theme"]`) and
 * the resolved `<html data-theme>`. Board layout offsets stay with
 * `TaskGraphView` (`localStorage["myrlet.atlas.positions"]`). Mount exactly
 * once at the app root.
 */

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

export type Theme = "system" | "light" | "dark";

type ResolvedTheme = "light" | "dark";

/** Ordered appearance options: System follows the browser, or lock Light / Dark. */
export const THEMES: readonly { readonly id: Theme; readonly label: string }[] = [
  { id: "system", label: "System" },
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
];

export const THEME_STORAGE_KEY = "myrlet.theme";

const THEME_IDS: readonly Theme[] = THEMES.map((theme) => theme.id);

function isTheme(value: unknown): value is Theme {
  return typeof value === "string" && (THEME_IDS as readonly string[]).includes(value);
}

/** Read the persisted appearance, defaulting to `system` when nothing is stored. */
function readStoredTheme(): Theme {
  if (typeof window === "undefined") {
    return "system";
  }
  try {
    const stored = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (isTheme(stored)) {
      return stored;
    }
  } catch {
    // Storage can be unavailable (privacy mode); follow the browser instead.
  }
  return "system";
}

/** The browser's current `prefers-color-scheme`, safe under jsdom/SSR. */
function readSystemTheme(): ResolvedTheme {
  if (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches
  ) {
    return "dark";
  }
  return "light";
}

export function useAppearance(): {
  readonly theme: Theme;
  setTheme: (theme: Theme) => void;
} {
  const [theme, setThemeState] = useState<Theme>(readStoredTheme);
  const [systemTheme, setSystemTheme] = useState<ResolvedTheme>(readSystemTheme);

  // Hold paint transitions at zero through one complete repaint. A rapid second
  // change owns the release frame; geometry and opacity keep their own timing.
  const release = useRef<number | null>(null);
  const apply = useCallback((resolved: ResolvedTheme) => {
    const root = document.documentElement;
    if (root.dataset.theme === resolved) return;
    if (release.current !== null) cancelAnimationFrame(release.current);
    root.dataset.themeSwitching = "";
    root.dataset.theme = resolved;
    release.current = requestAnimationFrame(() => {
      release.current = requestAnimationFrame(() => {
        delete root.dataset.themeSwitching;
        release.current = null;
      });
    });
  }, []);
  useLayoutEffect(() => () => {
    if (release.current !== null) cancelAnimationFrame(release.current);
    delete document.documentElement.dataset.themeSwitching;
  }, []);

  // Resolve before paint, including a preference changed by another open tab.
  useLayoutEffect(() => {
    apply(theme === "system" ? systemTheme : theme);
  }, [apply, theme, systemTheme]);

  useEffect(() => {
    function sync(event: StorageEvent) {
      if (event.key === THEME_STORAGE_KEY || event.key === null) setThemeState(readStoredTheme());
    }
    window.addEventListener("storage", sync);
    return () => window.removeEventListener("storage", sync);
  }, []);

  /* Follow OS/browser appearance live while the preference is System. */
  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
      return;
    }
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    if (typeof media.addEventListener !== "function") {
      return;
    }
    const onChange = (event: MediaQueryListEvent): void => {
      setSystemTheme(event.matches ? "dark" : "light");
    };
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, []);

  const setTheme = useCallback((next: Theme) => {
    // Apply the choice in the input event, even if the workspace is rendering
    // a large update or storage is unavailable.
    const resolved = next === "system" ? readSystemTheme() : next;
    apply(resolved);
    if (next === "system") setSystemTheme(resolved);
    setThemeState(next);
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, next);
    } catch {
      // Persisting the theme is best-effort.
    }
  }, [apply]);

  return { theme, setTheme };
}
