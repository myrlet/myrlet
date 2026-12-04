import { useId, useLayoutEffect, useRef, useState } from "react";
import { Copy, FileText, X } from "lucide-react";

export function TaskRequirements({ prompt, onCopyText }: {
  readonly prompt: string;
  readonly onCopyText: (label: string, value: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useLayoutEffect(() => {
    if (open) dialog.current?.showModal();
  }, [open]);

  return <>
    <button className="task-requirements-trigger" type="button" aria-haspopup="dialog" aria-label="原始任务要求"
      title="原始任务要求" onClick={() => setOpen(true)}><FileText size={14} aria-hidden="true" />任务要求</button>
    {open && <dialog ref={dialog} className="task-requirements-dialog" aria-labelledby={titleId}
      onClose={() => setOpen(false)}
      onKeyDown={event => {
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          dialog.current?.close();
        }
      }}
      onClick={event => {
        if (event.target !== event.currentTarget) return;
        const rect = event.currentTarget.getBoundingClientRect();
        if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom) dialog.current?.close();
      }}>
      <header><h3 id={titleId}>原始任务要求</h3>
        <button type="button" className="icon-button" aria-label="复制原始任务要求" title="复制原始任务要求" onClick={() => onCopyText("Prompt", prompt)}><Copy size={14} /></button>
        <button type="button" className="icon-button" aria-label="关闭" title="关闭" autoFocus onClick={() => dialog.current?.close()}><X size={15} /></button>
      </header>
      <pre tabIndex={0}>{prompt}</pre>
    </dialog>}
  </>;
}
