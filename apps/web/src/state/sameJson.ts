/** Compare decoded Hub data, including nested corrections and displayed key order.
 * IDs, counts and timestamps alone do not establish that two reads are identical. */
export function sameJson(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (!left || !right || typeof left !== "object" || typeof right !== "object") return false;
  if (Array.isArray(left)) {
    return Array.isArray(right) && left.length === right.length &&
      left.every((value, i) => sameJson(value, right[i]));
  }
  if (Array.isArray(right)) return false;
  const keys = Object.keys(left);
  const other = Object.keys(right);
  return keys.length === other.length && keys.every((key, i) => key === other[i] &&
    sameJson((left as Record<string, unknown>)[key], (right as Record<string, unknown>)[key]));
}
