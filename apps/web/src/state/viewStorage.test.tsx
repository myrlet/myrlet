import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { DEFAULT_ATLAS_STORAGE_KEY, readStoredOffsets } from "../components/atlas/atlasOffsets";
import { THEME_STORAGE_KEY, useAppearance } from "./useAppearance";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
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
