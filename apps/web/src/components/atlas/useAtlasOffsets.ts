/** Persist manual offsets on drag end. Rearranging one canvas must leave
 * positions belonging to other spaces and perspectives untouched. */
import { useCallback, useEffect, useRef, useState } from "react";
import type { MutableRefObject } from "react";

import {
  readStoredOffsets,
  writeStoredOffsets,
} from "./atlasOffsets";
import type { AtlasOffsets } from "./atlasOffsets";

interface UseAtlasOffsetsResult {
  readonly offsets: AtlasOffsets;
  readonly offsetsRef: MutableRefObject<AtlasOffsets>;
  readonly setOffsets: (next: AtlasOffsets) => void;
  readonly saveOffsets: (next: AtlasOffsets) => void;
  readonly resetPositions: (ids: readonly string[]) => void;
}

export function useAtlasOffsets(storageKey: string | null): UseAtlasOffsetsResult {
  const [offsets, setOffsetsState] = useState<AtlasOffsets>(() => storageKey ? readStoredOffsets(storageKey) : {});
  const offsetsRef = useRef<AtlasOffsets>(offsets);
  const storageKeyRef = useRef(storageKey);

  const setOffsets = useCallback((next: AtlasOffsets) => {
    offsetsRef.current = next;
    setOffsetsState(next);
  }, []);

  // A different storage key starts with its own offsets.
  useEffect(() => {
    if (storageKeyRef.current === storageKey) return;
    storageKeyRef.current = storageKey;
    const stored = storageKey ? readStoredOffsets(storageKey) : {};
    offsetsRef.current = stored;
    setOffsetsState(stored);
  }, [storageKey]);

  const saveOffsets = useCallback((next: AtlasOffsets) => {
    setOffsets(next);
    if (storageKeyRef.current) writeStoredOffsets(storageKeyRef.current, next);
  }, [setOffsets]);

  const resetPositions = useCallback((ids: readonly string[]) => {
    if (!ids.some(id => offsetsRef.current[id])) return;
    const next = { ...offsetsRef.current };
    for (const id of ids) delete next[id];
    saveOffsets(next);
  }, [saveOffsets]);

  return { offsets, offsetsRef, setOffsets, saveOffsets, resetPositions };
}
