import type { SpaceAccessLevel, SpaceGrantList, WorkerRecord } from "../api/types";

export const ACCESS_LABELS: Record<SpaceAccessLevel, string> = {
  read: "Read",
  execute: "Execute",
  collaborate: "Collaborate",
};

/** A grant describes Space rights. Approval, Worker tier and live capacity
 * remain independent. Existing claims survive a grant change. */
export function spaceAccess(worker: WorkerRecord, spaceId: string, grants?: SpaceGrantList | null) {
  if (worker.revoked || worker.approval === "revoked") return "Revoked";
  if (spaceId === "general") return worker.approval === "approved" ? "Collaborate" : "Pending approval";
  if (!grants || grants.spaceId !== spaceId) return null;
  const grant = grants.grants.find(row => row.workerId === worker.workerId);
  return grant ? ACCESS_LABELS[grant.level] : "No grant";
}
