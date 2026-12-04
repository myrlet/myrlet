/**
 * One Escape layer stack for every overlay and popover.
 *
 * A single window listener dispatches Escape to the topmost active layer only;
 * otherwise several capture-phase listeners would close multiple surfaces at
 * once, since `stopPropagation` cannot stop siblings on the same target.
 */

import { useEffect, useRef } from "react";

interface EscapeLayer {
  readonly id: symbol;
  readonly handler: () => void;
}

const layers: EscapeLayer[] = [];
let listening = false;

function onKeyDown(event: KeyboardEvent): void {
  if (event.key !== "Escape" || event.defaultPrevented) {
    return;
  }
  const top = layers[layers.length - 1];
  if (top === undefined) {
    return;
  }
  event.preventDefault();
  event.stopImmediatePropagation();
  top.handler();
}

function ensureListener(): void {
  if (listening || typeof window === "undefined") {
    return;
  }
  window.addEventListener("keydown", onKeyDown, true);
  listening = true;
}

function releaseListener(): void {
  if (!listening || layers.length > 0 || typeof window === "undefined") {
    return;
  }
  window.removeEventListener("keydown", onKeyDown, true);
  listening = false;
}

/** Register one handler while `active`; only the most recently mounted layer wins. */
export function useEscapeLayer(active: boolean, handler: () => void): void {
  const handlerRef = useRef(handler);
  handlerRef.current = handler;
  const idRef = useRef<symbol | null>(null);
  if (idRef.current === null) {
    idRef.current = Symbol("escape-layer");
  }

  useEffect(() => {
    if (!active) {
      return;
    }
    const id = idRef.current;
    if (id === null) {
      return;
    }
    const layer: EscapeLayer = { id, handler: () => handlerRef.current() };
    layers.push(layer);
    ensureListener();
    return () => {
      const index = layers.findIndex((entry) => entry.id === id);
      if (index >= 0) {
        layers.splice(index, 1);
      }
      releaseListener();
    };
  }, [active]);
}
