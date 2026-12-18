/** In-place Worker attribute editor: display name and tier. */

import type { PermissionTier } from "../../api/types";

const TIERS: readonly { readonly value: PermissionTier; readonly label: string }[] = [
  { value: "worker", label: "Worker" },
  { value: "owner", label: "Owner" },
];

export interface WorkerEditFormProps {
  readonly workerId: string;
  readonly draftName: string;
  readonly onDraftNameChange: (value: string) => void;
  readonly draftTier: PermissionTier;
  readonly onDraftTierChange: (tier: PermissionTier) => void;
  readonly busy: boolean;
  readonly onSubmit: () => void;
  readonly onCancel: () => void;
}

export function WorkerEditForm({
  workerId,
  draftName,
  onDraftNameChange,
  draftTier,
  onDraftTierChange,
  busy,
  onSubmit,
  onCancel,
}: WorkerEditFormProps) {
  return (
    <form
      id="worker-edit-form"
      className="worker-edit-form"
      aria-label={`Edit attributes for ${workerId}`}
      onSubmit={(event) => {
        event.preventDefault();
        onSubmit();
      }}
    >
      <label className="field">
        <span className="field-label">Display name</span>
        <input
          className="input"
          value={draftName}
          maxLength={64}
          placeholder={workerId}
          onChange={(event) => onDraftNameChange(event.target.value)}
        />
      </label>
      <div className="field">
        <span className="field-label">Permission tier</span>
        <div className="worker-tier-segment" role="group" aria-label="Permission tier">
          {TIERS.map((tier) => (
            <button
              key={tier.value}
              type="button"
              className="worker-tier-option"
              data-active={draftTier === tier.value}
              aria-pressed={draftTier === tier.value}
              onClick={() => onDraftTierChange(tier.value)}
            >
              {tier.label}
            </button>
          ))}
        </div>
        <span className="field-hint">
          The <span className="mono">admin</span> tier is never assigned to a Worker.
        </span>
      </div>
      <div className="worker-edit-actions">
        <button
          type="submit"
          className="button button-sm button-primary"
          aria-busy={busy ? "true" : undefined}
          disabled={busy}
        >
          {busy ? "Saving…" : "Save"}
        </button>
        <button
          type="button"
          className="button button-sm"
          disabled={busy}
          onClick={onCancel}
        >
          Cancel
        </button>
      </div>
    </form>
  );
}
