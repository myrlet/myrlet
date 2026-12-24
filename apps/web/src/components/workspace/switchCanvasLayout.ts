import { flushSync } from "react-dom";

const activeTransitions = new WeakMap<HTMLElement, ViewTransition>();

/** Name only the live cards intersecting each projection's actual scrollport. */
function markVisible(root: HTMLElement) {
  const port = root.querySelector(".worker-sections, .atlas-stage");
  if (!port) return [];
  const bounds = port.getBoundingClientRect();
  const top = port.querySelector(".staging-head")?.getBoundingClientRect().bottom ?? bounds.top;
  const cards = Array.from(port.querySelectorAll<HTMLElement>(".atlas-node, .slot-task-card, .timeline-lane[data-task-id]"));
  const visible = cards.filter((card) => {
    if (!["queued", "starting", "running", "idle", "closing", "draft", "held"].includes(card.dataset.status ?? "")) return false;
    const rect = card.getBoundingClientRect();
    return (
      rect.width > 0 &&
      rect.height > 0 &&
      rect.bottom > top &&
      rect.top < bounds.bottom &&
      rect.right > bounds.left &&
      rect.left < bounds.right
    );
  });
  for (const card of visible) card.style.viewTransitionName = `task-${CSS.escape(card.dataset.taskId!)}`;
  return visible;
}

/** An absent update means the operator reselected the still-visible layout
 * before a pending transition reached its update callback. */
export function switchCanvasLayout(root: HTMLElement | null, update?: () => void) {
  const prior = root ? activeTransitions.get(root) : undefined;
  if (prior && root) {
    prior.skipTransition();
    activeTransitions.delete(root);
    for (const previous of root.querySelectorAll<HTMLElement>('[style*="view-transition-name"]')) {
      previous.style.removeProperty("view-transition-name");
    }
  }
  if (!update) return;
  if (!root || !document.startViewTransition || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    update();
    return;
  }
  const cards = markVisible(root);
  const transition = document.startViewTransition(() => {
    if (activeTransitions.get(root) !== transition || !root.isConnected) return;
    flushSync(update);
    cards.push(...markVisible(root));
  });
  activeTransitions.set(root, transition);
  void transition.ready.catch(() => {});
  void transition.finished.finally(() => {
    if (activeTransitions.get(root) !== transition) return;
    activeTransitions.delete(root);
    for (const card of cards) card.style.removeProperty("view-transition-name");
  });
}
