import { useRef } from "react";
import { Button } from "../../shared/ui/Button";
import { useInlineConfirmation } from "../../shared/ui/useInlineConfirmation";

export const PROMPT_MAX_BYTES = 64 * 1024;
const encoder = new TextEncoder();

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  return `${(kib / 1024).toFixed(1)} MiB`;
}

export function PromptEditor({ draft, dirty, saving, scope, onChange, onSave, onCancel }: {
  draft: string;
  dirty: boolean;
  saving: boolean;
  scope: string;
  onChange: (text: string) => void;
  onSave: () => void;
  onCancel: () => void;
}) {
  const editor = useRef<HTMLTextAreaElement>(null);
  const discard = useInlineConfirmation<true>(saving);
  const bytes = encoder.encode(draft).length;
  const over = bytes > PROMPT_MAX_BYTES;
  const error = !draft.trim() ? "A Prompt cannot be blank." : over
    ? `The Prompt is ${formatBytes(bytes)}; the limit is ${formatBytes(PROMPT_MAX_BYTES)}.` : null;
  function requestCancel() {
    if (dirty) discard.open(true, editor.current);
    else onCancel();
  }

  return <div className="prompts-editor">
    <label className="prompts-editor-label" htmlFor="prompts-editor-text">Markdown</label>
    <textarea
      ref={editor}
      autoFocus
      id="prompts-editor-text"
      className="prompts-editor-textarea"
      value={draft}
      readOnly={saving}
      spellCheck={false}
      aria-describedby="prompts-editor-size"
      onChange={event => onChange(event.target.value)}
      onKeyDown={event => {
        if (event.nativeEvent.isComposing || event.defaultPrevented || saving) return;
        if ((event.metaKey || event.ctrlKey) && event.key === "Enter" && !error) {
          event.preventDefault();
          onSave();
        } else if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          requestCancel();
        }
      }}
    />
    {discard.value && (
      <div className="prompts-confirm" role="alertdialog" aria-label="Discard unsaved Prompt draft" onKeyDown={discard.onKeyDown}>
        <p className="prompts-confirm-text">Discard unsaved edits to {scope}?</p>
        <div className="prompts-confirm-actions">
          <Button ref={discard.cancelRef} size="sm" onClick={discard.cancel} disabled={saving}>Keep editing</Button>
          <Button size="sm" variant="danger" onClick={onCancel} disabled={saving}>Discard</Button>
        </div>
      </div>
    )}
    <div className="prompts-editor-foot">
      <span id="prompts-editor-size" className="prompts-editor-size tabular" data-over={over || undefined}>
        {formatBytes(bytes)} / {formatBytes(PROMPT_MAX_BYTES)}
      </span>
      {error && <span className="prompts-editor-error" role="alert">{error}</span>}
      {!discard.value && <>
        <span className="header-spacer" />
        <Button size="sm" onClick={requestCancel} disabled={saving}>Cancel</Button>
        <Button size="sm" variant="primary" onClick={onSave} aria-busy={saving || undefined} disabled={saving || !!error}>
          {saving ? "Saving…" : "Save"}
        </Button>
      </>}
    </div>
  </div>;
}
