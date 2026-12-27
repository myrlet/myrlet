import { StrictMode, useEffect } from "react";
import { act, renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useToasts } from "./useToasts";

it("keeps same-text alert targets and timers separate but counts repeated feedback", () => {
  vi.useFakeTimers();
  const { result, unmount } = renderHook(() => useToasts());
  try {
    const opened: string[] = [];
    act(() => {
      for (const id of ["a", "b"]) {
        result.current.notify("Owner mentioned", "neutral", {
          label: "Open Space Chat", onAction: () => opened.push(id),
        }, id);
      }
      result.current.notify("Copied ID");
      result.current.notify("Copied ID");
    });
    const [copy, latest, first] = result.current.toasts;
    expect(copy.count).toBe(2);
    latest.action!.onAction();
    first.action!.onAction();
    expect(opened).toEqual(["b", "a"]);
    act(() => {
      result.current.pauseToast(first.id);
      vi.advanceTimersByTime(5000);
    });
    expect(result.current.toasts).toEqual([first]);
    act(() => result.current.resumeToast(first.id));
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    unmount();
    vi.useRealTimers();
  }
});

it("expires restore-time alerts in StrictMode and clears the queue on session loss", () => {
  vi.useFakeTimers();
  const { result, rerender, unmount } = renderHook((active: boolean) => {
    const queue = useToasts(active);
    useEffect(() => {
      if (active && !queue.announced.has("restore")) {
        queue.announced.add("restore");
        queue.notify("Owner mentioned", "neutral", undefined, "restore");
      }
    }, [active, queue.announced, queue.notify]);
    return queue;
  }, { initialProps: false, wrapper: StrictMode });
  try {
    rerender(true);
    expect(result.current.toasts).toHaveLength(1);
    act(() => { vi.advanceTimersByTime(5000); });
    expect(result.current.toasts).toHaveLength(0);
    act(() => result.current.notify("Previous session"));
    rerender(false);
    expect(result.current.toasts).toHaveLength(0);
    expect(result.current.announced.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    unmount();
    vi.useRealTimers();
  }
});
