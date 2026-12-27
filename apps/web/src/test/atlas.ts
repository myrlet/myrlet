import { act, cleanup } from "@testing-library/react";
import { vi } from "vitest";
import { useWorkspaceStore } from "../state/useWorkspaceStore";

/** Install per test so unmount cancels the camera's own timers before restoring the clock. */
export function setupAtlas() {
  vi.useFakeTimers();
  return () => {
    cleanup();
    useWorkspaceStore.getState().resetWorkspaceUi();
    vi.restoreAllMocks();
    vi.useRealTimers();
  };
}

export function stageSize(stage: HTMLElement): void {
  Object.defineProperty(stage, "clientWidth", { configurable: true, value: 1200 });
  Object.defineProperty(stage, "clientHeight", { configurable: true, value: 800 });
}

export function settleCamera(): void {
  act(() => { vi.runOnlyPendingTimers(); });
}

export function wheel(stage: HTMLElement, init: WheelEventInit = { deltaY: 120 }): void {
  act(() => {
    stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, ...init }));
  });
}

export function transformOf(container: HTMLElement): string {
  return container.querySelector<HTMLElement>(".atlas-world")?.style.transform ?? "";
}
