/** In-place Worker attribute editor: display name, tier, and roles. */

import type { PermissionTier } from "../../api/types";

const TIERS: readonly { readonly value: PermissionTier; readonly label: string }[] = [
  { value: "worker", label: "Worker" },
  { value: "owner", label: "Owner" },
];

export interface WorkerEditFormProps {
  readonly workerId: string;
  readonly draftName: string;
  readonly onDraftNameChange: (value: string) => void;
  readonly draftRoles: readonly string[];
  readonly onDraftRolesChange: (roles: string[]) => void;
  readonly draftRole: string;
  readonly onDraftRoleChange: (value: string) => void;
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
  draftRoles,
  onDraftRolesChange,
  draftRole,
  onDraftRoleChange,
  draftTier,
  onDraftTierChange,
  busy,
  onSubmit,
  onCancel,
}: WorkerEditFormProps) {
  const addRole = (value: string): void => {
    const role = value.trim();
    if (role === "" || draftRoles.includes(role)) {
      onDraftRoleChange("");
      return;
    }
    onDraftRolesChange([...draftRoles, role]);
    onDraftRoleChange("");
  };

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
      <div className="field">
        <span className="field-label">Roles</span>
        <ul className="worker-role-chips" aria-label="Roles">
          {draftRoles.map((role) => (
            <li key={role} className="worker-role-chip">
              <span>{role}</span>
              <button
                type="button"
                className="worker-role-remove"
                aria-label={`Remove role ${role}`}
                onClick={() =>
                  onDraftRolesChange(draftRoles.filter((item) => item !== role))
                }
              >
                ×
              </button>
            </li>
          ))}
        </ul>
        <input
          className="input"
          aria-label="Add role"
          placeholder={draftRoles.length === 0 ? "coding, build…" : "Add a role…"}
          value={draftRole}
          onChange={(event) => onDraftRoleChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Enter") {
              event.preventDefault();
              addRole(draftRole);
            } else if (
              event.key === "Backspace" &&
              draftRole === "" &&
              draftRoles.length > 0
            ) {
              event.preventDefault();
              onDraftRolesChange(draftRoles.slice(0, -1));
            }
          }}
        />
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
