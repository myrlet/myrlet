import type { OsFamily } from "../../api/types";
import { normalizeOsFamily, osFamilyLabel } from "../../model/workerInventory";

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

function ink(id: string) {
  let hash = 2166136261;
  for (let i = 0; i < id.length; i++) hash = Math.imul(hash ^ id.charCodeAt(i), 16777619);
  return (hash >>> 12) % 6;
}

function OsGlyph({ family }: { readonly family: OsFamily }) {
  if (family === "linux") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <path
          fill="currentColor"
          fillRule="evenodd"
          d="M12 2.8c-2.4 0-4.2 1.8-4.2 4.2 0 1 .2 1.8.2 2.7 0 1.5-1.6 3.6-2.1 5.5-.3 1.2.2 2.2 1.3 2.2h9.6c1.1 0 1.6-1 1.3-2.2-.5-1.9-2.1-4-2.1-5.5 0-.9.2-1.7.2-2.7 0-2.4-1.8-4.2-4.2-4.2zm-1.8 3.3a.8.8 0 100 1.6.8.8 0 000-1.6zm3.6 0a.8.8 0 100 1.6.8.8 0 000-1.6zM12 8.4l1.1 1.5h-2.2L12 8.4z"
        />
      </svg>
    );
  }
  if (family === "macos") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <path
          fill="currentColor"
          d="M18.71 19.5c-.83 1.24-1.71 2.45-3.05 2.47-1.34.03-1.77-.79-3.29-.79-1.53 0-2 .77-3.27.82-1.31.05-2.3-1.32-3.14-2.53C4.25 17 2.94 12.45 4.7 9.39c.87-1.52 2.43-2.48 4.12-2.51 1.28-.02 2.5.87 3.29.87.78 0 2.26-1.07 3.81-.91.65.03 2.47.26 3.64 1.98-.09.06-2.17 1.28-2.15 3.81.03 3.02 2.65 4.03 2.68 4.04-.03.07-.42 1.44-1.38 2.83M15.97 6.33c.64-.78 1.08-1.86.96-2.94-.93.04-2.05.62-2.72 1.4-.58.67-1.09 1.76-.95 2.81 1.04.08 2.09-.53 2.71-1.27z"
        />
      </svg>
    );
  }
  if (family === "windows") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <path
          fill="currentColor"
          d="M3 5.5 10.5 4.4v7.1H3zM11.5 4.3 21 3v8.5h-9.5zM3 12.5h7.5v7.1L3 18.5zM11.5 12.5H21V21l-9.5-1.4z"
        />
      </svg>
    );
  }
  if (family === "android") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <path
          fill="currentColor"
          fillRule="evenodd"
          d="m8.6 3.8 1.1 1.9a7.5 7.5 0 0 1 4.6 0l1.1-1.9.9.5-1.1 1.9A5 5 0 0 1 17 9.4H7a5 5 0 0 1 1.8-3.2L7.7 4.3l.9-.5zm-.4 3.2a.8.8 0 1 0 0 1.6.8.8 0 0 0 0-1.6zm7.6 0a.8.8 0 1 0 0 1.6.8.8 0 0 0 0-1.6zM5 11.2h14v6.2a1.2 1.2 0 0 1-1.2 1.2h-2v1.7h-2v-1.7h-3.6v1.7h-2v-1.7h-2A1.2 1.2 0 0 1 5 17.4v-6.2z"
        />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <rect x="6.5" y="2.5" width="11" height="19" rx="2.4" fill="none" stroke="currentColor" strokeWidth="2" />
      <path d="M10 5.2h4" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      <circle cx="12" cy="18.4" r=".9" fill="currentColor" />
    </svg>
  );
}

export function WorkerMark({ id, label, osFamily }: {
  id: string;
  label: string;
  osFamily?: OsFamily | null;
}) {
  const family = normalizeOsFamily(osFamily);
  const tone = ink(id);
  if (family !== null) {
    const name = `${osFamilyLabel(family)} operating system`;
    return (
      <span
        className="worker-mark worker-mark-os"
        data-os={family}
        data-ink={tone}
        role="img"
        aria-label={name}
        title={name}
      >
        <OsGlyph family={family} />
      </span>
    );
  }
  return (
    <span className="worker-mark" data-initials={initials(label, id)} data-ink={tone} aria-hidden="true" />
  );
}
