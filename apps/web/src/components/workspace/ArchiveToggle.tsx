export function ArchiveToggle({
  count,
  included,
  onChange,
}: {
  count: number;
  included: boolean;
  onChange: (next: boolean) => void;
}) {
  if (!count) return null;
  return (
    <button
      type="button"
      className="bench-copy whitespace-nowrap aria-pressed:bg-well aria-pressed:text-accent"
      aria-pressed={included}
      onClick={() => onChange(!included)}
    >
      Include archived ({count})
    </button>
  );
}
