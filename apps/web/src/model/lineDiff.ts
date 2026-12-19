export type Change = { kind: "same" | "removed" | "added"; text: string };

/** Compare prior → current. Cap LCS memory for 64 KiB documents with many short lines. */
export function lineDiff(before: string, after: string): Change[] {
  const a = before ? before.split("\n") : [];
  const b = after ? after.split("\n") : [];
  const lines: Change[] = [];
  let start = 0, end = a.length, last = b.length;
  while (start < end && a[start] === b[start]) lines.push({ kind: "same", text: a[start++] });
  while (end > start && last > start && a[end - 1] === b[last - 1]) { end--; last--; }
  const width = last - start + 1;
  const size = (end - start + 1) * width;
  const lengths = size <= 2_000_000 ? new Uint32Array(size) : null;
  const at = (i: number, j: number) => (i - start) * width + j - start;
  if (lengths) for (let i = end - 1; i >= start; i--) {
    for (let j = last - 1; j >= start; j--) {
      lengths[at(i, j)] = a[i] === b[j] ? 1 + lengths[at(i + 1, j + 1)]
        : Math.max(lengths[at(i + 1, j)], lengths[at(i, j + 1)]);
    }
  }
  let i = start, j = start;
  while (i < end || j < last) {
    if (i < end && j < last && a[i] === b[j]) {
      lines.push({ kind: "same", text: a[i++] });
      j++;
    } else if (j === last || (i < end && (!lengths || lengths[at(i + 1, j)] >= lengths[at(i, j + 1)]))) {
      lines.push({ kind: "removed", text: a[i++] });
    } else lines.push({ kind: "added", text: b[j++] });
  }
  while (i < a.length) lines.push({ kind: "same", text: a[i++] });
  return lines;
}
