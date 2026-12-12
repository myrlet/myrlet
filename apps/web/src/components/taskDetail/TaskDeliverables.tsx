/**
 * Former Deliverables surface, retained as a thin compatibility wrapper.
 *
 * New code should render `ResultAndArtifacts` directly: it carries the Result,
 * native Harness summary, Artifacts, and grouped Links, and is usable both in
 * the narrow Overview and the expanded workbench. This wrapper keeps the
 * historical props (`task`, `outputs`, `loaded`) working for existing callers
 * without duplicating the Result semantics; `loaded` only decides whether the
 * legacy "None yet" placeholder shows.
 */

import type { RefObject } from "react";

import type { HubClient } from "../../api/client";
import type { ArtifactMetadata, TaskRecord } from "../../api/types";
import type { TaskDeliverable } from "../../model/taskDeliverables";
import { ResultAndArtifacts, TaskRelatedResources } from "./ResultAndArtifacts";

export { TaskRelatedResources };
export { resultPreviewText as resultExcerpt } from "./ResultAndArtifacts";

export interface TaskDeliverablesProps {
  readonly task: TaskRecord;
  readonly outputs: readonly TaskDeliverable[];
  readonly loaded: boolean;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
  readonly onCopyText?: (label: string, text: string) => void;
  readonly onDownloadArtifact?: (artifact: ArtifactMetadata) => void;
  readonly clientRef?: RefObject<HubClient | null>;
}

export function TaskDeliverables(props: TaskDeliverablesProps) {
  return <ResultAndArtifacts {...props} showEmptyState={props.loaded} />;
}
