// Keep the color tied to the enrollment. Use the display name for the mark
// so operators can recognize a worker without learning a set of symbols.
function initials(label: string, id: string) {
  const words = label.match(/[\p{L}\p{N}]+/gu);
  if (!words || label === `Worker ${id.slice(-5)}` || label === id.slice(0, 12)) return id.slice(-2).toUpperCase();
  const [first, second] = Array.from(words[0]);
  if (/\p{Script=Han}/u.test(first)) return first;
  const last = words.length > 1 ? Array.from(words[words.length - 1])[0] : second;
  return Array.from((first + (last ?? "")).toUpperCase()).slice(0, 2).join("");
}

export function WorkerMark({ id, label }: { id: string; label: string }) {
  let hash = 2166136261;
  for (let i = 0; i < id.length; i++) hash = Math.imul(hash ^ id.charCodeAt(i), 16777619);
  return (
    <span className="worker-mark" data-initials={initials(label, id)} data-ink={(hash >>> 12) % 6} aria-hidden="true" />
  );
}
