/**
 * Former Deliverables surface, now the shared Result & Artifacts module.
 *
 * `ResultAndArtifacts` carries the Hub Result, the native Harness summary,
 * confirmed Artifacts, and grouped Links. It is the one presentation for both
 * the narrow Overview and the expanded workbench. This module keeps the old
 * import path for existing callers; new code should import the shared module
 * directly.
 */

export {
  ResultAndArtifacts as TaskDeliverables,
  ResultAndArtifacts,
  TaskRelatedResources,
  resultPreviewText as resultExcerpt,
} from "./ResultAndArtifacts";
export type { ResultAndArtifactsProps as TaskDeliverablesProps } from "./ResultAndArtifacts";
