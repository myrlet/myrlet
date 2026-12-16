import { afterEach, expect, it, vi } from "vitest";
import { switchCanvasLayout } from "./switchCanvasLayout";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(document, "startViewTransition");
  document.body.replaceChildren();
});

it("names only visible live cards and clears names when the transition finishes", async () => {
  const stage = document.createElement("div");
  stage.className = "atlas-stage";
  document.body.append(stage);
  const cards = ["queued", "held", "draft", "running", "finished", "cancelled", "queued"].map((status, index) => {
    const card = document.createElement("div");
    card.className = "atlas-node";
    card.dataset.status = status;
    card.dataset.taskId = String(index);
    stage.append(card);
    vi.spyOn(card, "getBoundingClientRect").mockReturnValue(new DOMRect(index === 6 ? 900 : 10, 10, 320, 208));
    return card;
  });
  vi.spyOn(stage, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 800, 600));
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  vi.stubGlobal("CSS", { escape: (text: string) => text });
  let finish!: () => void;
  const finished = new Promise<void>((resolve) => {
    finish = resolve;
  });
  Object.defineProperty(document, "startViewTransition", {
    configurable: true,
    value: (update: () => void) => ({ ready: Promise.resolve().then(update), finished }),
  });
  const update = vi.fn();
  switchCanvasLayout(document.body, update);
  await Promise.resolve();
  expect(update).toHaveBeenCalledOnce();
  expect(cards.filter((card) => card.style.viewTransitionName)).toHaveLength(4);
  finish();
  await finished;
  expect(cards.some((card) => card.style.viewTransitionName)).toBe(false);
});

it("switches immediately for reduced motion", () => {
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  const transition = vi.fn();
  Object.defineProperty(document, "startViewTransition", { configurable: true, value: transition });
  const update = vi.fn();
  switchCanvasLayout(document.body, update);
  expect(update).toHaveBeenCalledOnce();
  expect(transition).not.toHaveBeenCalled();
});

it("cancels a pending layout update when the visible projection is reselected", async () => {
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  const skipTransition = vi.fn();
  let apply!: () => void;
  Object.defineProperty(document, "startViewTransition", {
    configurable: true,
    value: (update: () => void) => {
      apply = update;
      return { ready: Promise.resolve(), finished: Promise.resolve(), skipTransition };
    },
  });
  const update = vi.fn();
  switchCanvasLayout(document.body, update);
  switchCanvasLayout(document.body);
  apply();
  expect(skipTransition).toHaveBeenCalledOnce();
  expect(update).not.toHaveBeenCalled();
});
