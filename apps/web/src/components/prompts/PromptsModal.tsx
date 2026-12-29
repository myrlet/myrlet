import "./prompts-modal.css";
import { useEffect, useRef, useState, type RefObject } from "react";
import { BookText } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { WorkerRecord } from "../../api/types";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { Button } from "../../shared/ui/Button";
import { MasterDetail } from "../../shared/ui/PanelLayout";
import { SettingsDialog } from "../../shared/ui/SettingsDialog";
import { useInlineConfirmation } from "../../shared/ui/useInlineConfirmation";
import { PromptPreview } from "./PromptPreview";
import { hubPrompt, PromptScopeTree, type PromptSelection } from "./PromptScopeTree";
import { usePrompts } from "./usePrompts";

export interface PromptsModalProps {
  readonly promptKey?: string;
  readonly refreshRevision?: number;
  readonly clientRef: RefObject<HubClient | null>;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly canManage?: boolean;
  readonly returnFocusRef?: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

export function PromptsModal({
  promptKey, refreshRevision, clientRef, spaces, workers, canManage = true, returnFocusRef, onClose, onCopyText,
}: PromptsModalProps) {
  const [selection, select] = useState<PromptSelection>(() => promptKey
    ? { kind: "named", id: promptKey, label: promptKey, promptName: promptKey }
    : hubPrompt);
  const { id, kind } = selection;
  const {
    configured, listLoading, listError, detail, revision, refresh, drafts, setDraft, write, saving, actionError, dismissError,
  } = usePrompts(clientRef, id, refreshRevision);
  const closeRef = useRef<HTMLButtonElement>(null);
  const discard = useInlineConfirmation<{ leave: () => void }>();

  // Dismissal and settings navigation both unmount the in-memory drafts.
  function beforeLeave(leave: () => void) {
    if (!drafts.size) return leave();
    const active = document.activeElement;
    discard.open({ leave }, active instanceof HTMLElement && active !== document.body ? active : closeRef.current);
  }

  useEffect(() => {
    if (kind === "space" && !spaces.some(space => `space:${space.id}` === id)) select(hubPrompt);
    if (kind === "worker" && !workers.some(worker => `worker:${worker.workerId}` === id)) select(hubPrompt);
    if (kind === "named" && id !== promptKey && !listLoading && !listError && !saving && !configured.has(id)) select(hubPrompt);
  }, [id, promptKey, kind, spaces, workers, listLoading, listError, saving, configured]);

  return (
    <SettingsDialog wide label="Prompts" icon={<BookText size={15} aria-hidden />}
      onClose={onClose} beforeLeave={beforeLeave} closeRef={closeRef} returnFocus={returnFocusRef}
      onRefresh={refresh} busy={listLoading || saving}
      meta={<>
        <span className="prompts-modal-count tabular">{configured.size}</span>
        <span className="prompts-modal-order" title="Configured Prompts are delivered together in order (Hub → Space → Worker) in each Task's immutable first-claim Context snapshot; unconfigured scopes are omitted">
          Effective order: Hub → Space → Worker
        </span>
      </>}>
      {discard.value ? (
        <div
          className="prompts-confirm"
          role="alertdialog"
          aria-label="Unsaved Prompt changes"
          onKeyDown={discard.onKeyDown}
        >
          <p className="prompts-confirm-text">
            Discard unsaved edits in {drafts.size} {drafts.size === 1 ? "scope" : "scopes"}?
          </p>
          <div className="prompts-confirm-actions">
            <Button
              ref={discard.cancelRef}
              size="sm"
              onClick={discard.cancel}
            >
              Keep editing
            </Button>
            <Button
              size="sm" variant="danger"
              onClick={() => {
                discard.value?.leave();
                discard.close();
              }}
            >
              Discard &amp; close
            </Button>
          </div>
        </div>
      ) : null}

      <MasterDetail>
        <aside className="settings-rail" aria-label="Prompt scopes">
          {listError !== null ? (
            <p className="prompts-empty prompts-error" role="alert">
              {listError}
            </p>
          ) : listLoading && configured.size === 0 ? (
            <p className="prompts-empty">Loading Prompts…</p>
          ) : (
            <PromptScopeTree
              spaces={spaces}
              workers={workers}
              configured={configured}
              unsavedScopes={drafts}
              selection={selection}
              onSelect={select}
            />
          )}
        </aside>

        {id === promptKey && !detail.loading && !detail.error && !detail.record ? (
          <p className="prompts-empty prompts-error" role="alert">Referenced prompt not found — {id}</p>
        ) : (
          <PromptPreview
            key={id}
            client={clientRef.current}
            revision={revision}
            selection={selection}
            summary={configured.get(id)}
            {...detail}
            saving={saving}
            canManage={canManage}
            unsavedDraft={drafts.get(id)}
            onDraftChange={setDraft}
            onCopyText={onCopyText}
            onWrite={write}
            actionError={actionError}
            dismissError={dismissError}
          />
        )}
      </MasterDetail>
    </SettingsDialog>
  );
}
