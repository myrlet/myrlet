import { Copy } from "lucide-react";
import { IconButton } from "../shared/ui/Button";

export function CommandBlock({ title, label, command, onCopy }: {
  title: string;
  label: string;
  command: string;
  onCopy: () => void;
}) {
  return (
    <div className="flex flex-col gap-2 rounded-control border border-subtle bg-canvas p-3">
      <span className="text-secondary">{title}</span>
      <div className="flex items-center justify-between gap-2">
        <pre className="min-w-0 overflow-x-auto">{command}</pre>
        <IconButton label={label} onClick={onCopy}><Copy size={14} aria-hidden /></IconButton>
      </div>
    </div>
  );
}
