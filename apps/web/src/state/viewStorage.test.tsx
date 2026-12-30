import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { DEFAULT_ATLAS_STORAGE_KEY, readStoredOffsets, writeStoredOffsets } from "../components/atlas/atlasOffsets";
import { THEME_STORAGE_KEY, useAppearance } from "./useAppearance";
import { useVisit } from "./useVisit";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  delete document.documentElement.dataset.theme;
  localStorage.removeItem(THEME_STORAGE_KEY);
  localStorage.removeItem(DEFAULT_ATLAS_STORAGE_KEY);
});

it.each(["not-json", "null", "[]", "11"])("falls back for invalid offset shape %s", value => {
  localStorage.setItem(DEFAULT_ATLAS_STORAGE_KEY, value);
  expect(readStoredOffsets(DEFAULT_ATLAS_STORAGE_KEY)).toEqual({});
});

it("keeps valid offsets alongside broken entries without changing the object prototype", () => {
  localStorage.setItem(DEFAULT_ATLAS_STORAGE_KEY,
    `{"good":{"x":-12.5,"y":20},"broken":{"x":"0","y":0},"huge":{"x":1e300,"y":0},"__proto__":{"x":5,"y":5}}`);
  const result = readStoredOffsets(DEFAULT_ATLAS_STORAGE_KEY);
  expect(result).toEqual({ good: { x: -12.5, y: 20 } });
  expect(Object.getPrototypeOf(result)).toBe(Object.prototype);
});

it("uses system appearance for an invalid saved theme", () => {
  localStorage.setItem(THEME_STORAGE_KEY, "{broken");
  expect(renderHook(() => useAppearance()).result.current.theme).toBe("system");
});

it("can mount when browser storage reads throw", () => {
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("Storage denied"); });
  expect(renderHook(() => useAppearance()).result.current.theme).toBe("system");
  expect(readStoredOffsets(DEFAULT_ATLAS_STORAGE_KEY)).toEqual({});
});

it("applies Dark during the click, persists it and follows System only on request", () => {
  const media = Object.assign(new EventTarget(), { matches: false });
  vi.stubGlobal("matchMedia", () => media);
  const root = document.documentElement;
  const first = renderHook(useAppearance);
  expect(root.dataset.theme).toBe("light");
  act(() => {
    first.result.current.setTheme("dark");
    expect(root.dataset.theme).toBe("dark");
  });
  expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");
  first.unmount();
  const second = renderHook(useAppearance);
  expect(second.result.current.theme).toBe("dark");
  act(() => { media.dispatchEvent(Object.assign(new Event("change"), { matches: false })); });
  expect(root.dataset.theme).toBe("dark");
  localStorage.setItem(THEME_STORAGE_KEY, "system");
  act(() => { window.dispatchEvent(new StorageEvent("storage", { key: THEME_STORAGE_KEY })); });
  expect(root.dataset.theme).toBe("light");
  act(() => { media.dispatchEvent(Object.assign(new Event("change"), { matches: true })); });
  expect(root.dataset.theme).toBe("dark");
});

it("keeps paint transitions paused through the latest theme repaint only", () => {
  const callbacks = new Map<number, FrameRequestCallback>();
  let id = 0;
  vi.stubGlobal("requestAnimationFrame", (fn: FrameRequestCallback) => { callbacks.set(++id, fn); return id; });
  vi.stubGlobal("cancelAnimationFrame", (frame: number) => callbacks.delete(frame));
  function tick() {
    const pending = Array.from(callbacks.values());
    callbacks.clear();
    pending.forEach(fn => fn(0));
  }
  const root = document.documentElement;
  root.dataset.theme = "light";
  const view = renderHook(useAppearance);
  act(() => view.result.current.setTheme("dark"));
  tick();
  act(() => view.result.current.setTheme("light"));
  tick();
  expect(root.hasAttribute("data-theme-switching")).toBe(true);
  tick();
  expect(root.hasAttribute("data-theme-switching")).toBe(false);
  act(() => view.result.current.setTheme("dark"));
  view.unmount();
  expect(callbacks.size).toBe(0);
  expect(root.hasAttribute("data-theme-switching")).toBe(false);
});

it("switches appearance when local storage denies writes", () => {
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("Storage denied"); });
  const { result } = renderHook(useAppearance);
  act(() => result.current.setTheme("dark"));
  expect(document.documentElement.dataset.theme).toBe("dark");
  expect(result.current.theme).toBe("dark");
});

it("persists only theme and Board offsets while visit timing stays in memory", () => {
  localStorage.clear();
  const setItem = vi.spyOn(Storage.prototype, "setItem");
  const appearance = renderHook(() => useAppearance());
  act(() => appearance.result.current.setTheme("dark"));
  writeStoredOffsets(DEFAULT_ATLAS_STORAGE_KEY, { "task-a": { x: 12, y: -4 } });
  const visit = renderHook(() => useVisit());
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
    window.dispatchEvent(new Event("pagehide"));
  });
  expect(visit.result.current).toBeNull();
  expect(Object.keys(localStorage).sort()).toEqual(
    [DEFAULT_ATLAS_STORAGE_KEY, THEME_STORAGE_KEY].sort(),
  );
  expect(setItem.mock.calls.map(([key]) => key).sort()).toEqual(
    [DEFAULT_ATLAS_STORAGE_KEY, THEME_STORAGE_KEY].sort(),
  );
});
