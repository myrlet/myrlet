import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEventHandler, RefObject } from "react";

export interface InlineConfirmation<T> {
  readonly value: T | null;
  readonly cancelRef: RefObject<HTMLButtonElement | null>;
  readonly open: (value: T, trigger: HTMLElement | null) => void;
  readonly cancel: () => void;
  readonly close: () => void;
  readonly onKeyDown: KeyboardEventHandler<HTMLElement>;
}

/**
 * One inline destructive confirmation layer: focus enters Cancel, Escape owns
 * only this layer, and cancelling returns focus to the triggering control.
 */
export function useInlineConfirmation<T>(disabled = false): InlineConfirmation<T> {
  const [value, setValue] = useState<T | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);
  const triggerRef = useRef<HTMLElement | null>(null);
  const restoreRef = useRef(false);
  const disabledRef = useRef(disabled);
  disabledRef.current = disabled;

  useEffect(() => {
    if (value !== null) {
      cancelRef.current?.focus({ preventScroll: true });
      return;
    }
    if (!restoreRef.current) return;
    restoreRef.current = false;
    const trigger = triggerRef.current;
    triggerRef.current = null;
    if (trigger?.isConnected && !trigger.matches(":disabled")) {
      trigger.focus({ preventScroll: true });
    }
  }, [value]);

  const open = useCallback((next: T, trigger: HTMLElement | null) => {
    triggerRef.current = trigger;
    restoreRef.current = false;
    setValue(next);
  }, []);

  const cancel = useCallback(() => {
    if (disabledRef.current) return;
    restoreRef.current = true;
    setValue(null);
  }, []);

  const close = useCallback(() => {
    restoreRef.current = false;
    triggerRef.current = null;
    setValue(null);
  }, []);

  const onKeyDown = useCallback<KeyboardEventHandler<HTMLElement>>((event) => {
    if (event.defaultPrevented || event.nativeEvent.isComposing || disabledRef.current) return;
    // Keep Tab in a confirmation group so Escape still dismisses just that layer.
    if (event.key === "Tab" && event.currentTarget.matches('[role="group"], [role="alertdialog"]')) {
      const actions = event.currentTarget.querySelectorAll<HTMLButtonElement>("button:enabled");
      const first = actions[0];
      const last = actions[actions.length - 1];
      if (event.target === (event.shiftKey ? first : last)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
      }
    }
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    cancel();
  }, [cancel]);

  return { value, cancelRef, open, cancel, close, onKeyDown };
}
