import type { KeyboardEvent } from "react";

/** Leave modified keys, IME input and shortcuts claimed by a child alone. */
export function isPlainKey(event: KeyboardEvent) {
  return !event.defaultPrevented && !event.nativeEvent.isComposing &&
    !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
}
