import { ArrowUpRight, ChevronRight, CircleDot, File, FileText, GitCommitHorizontal, GitPullRequest, Link2 } from "lucide-react";

import type { ArtifactMetadata, TaskRecord } from "../../api/types";
import type { TaskDeliverable } from "../../model/taskDeliverables";
import { hasResult } from "../../model/taskResult";

const presentation = {
  pullRequest: [GitPullRequest, "Pull Request"],
  issue: [CircleDot, "Issue"],
  commit: [GitCommitHorizontal, "Commit"],
  file: [File, "文件"],
  document: [FileText, "文档"],
  link: [Link2, "链接"],
} as const;

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  const mib = kib / 1024;
  return `${mib.toFixed(1)} MiB`;
}

function ResourceList({
  resources,
  ariaLabel,
  related = false,
}: {
  readonly resources: readonly TaskDeliverable[];
  readonly ariaLabel: string;
  readonly related?: boolean;
}) {
  return (
    <div className="resource-group" data-related={related || undefined}>
      <ul className="task-deliverable-list" aria-label={ariaLabel}>
        {resources.map((item) => {
          const [Icon, kind] = presentation[item.kind];
          const url = new URL(item.href);
          const isRepo = /^(?:github\.com|gitlab\.com)$/i.test(url.hostname);
          const repo = isRepo ? url.pathname.split("/").slice(1, 3).join("/") : url.hostname;
          const label =
            item.kind === "pullRequest" && url.pathname.includes("/merge_requests/")
              ? "Merge Request"
              : kind;
          return (
            <li key={item.href}>
              <a
                className="task-deliverable"
                href={item.href}
                target="_blank"
                rel="noopener noreferrer"
                title={item.href}
              >
                <Icon className="task-deliverable-icon" size={15} aria-hidden="true" />
                <span className="task-deliverable-copy">
                  <strong>{item.title}</strong>
                  <span>
                    {label} · {repo}
                  </span>
                </span>
                {item.status && (
                  <span className="resource-status" title={`报告记录的资源状态 · ${item.status}`}>
                    {item.status}
                  </span>
                )}
                <ArrowUpRight size={14} aria-hidden="true" />
              </a>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function ArtifactList({
  artifacts,
  onDownload,
}: {
  readonly artifacts: readonly ArtifactMetadata[];
  readonly onDownload?: (artifact: ArtifactMetadata) => void;
}) {
  if (artifacts.length === 0) return null;
  return (
    <ul className="task-deliverable-list" aria-label="Artifacts">
      {artifacts.map((artifact) => (
        <li key={artifact.id}>
          <a
            className="task-deliverable"
            href="#"
            title={`下载 ${artifact.name}`}
            onClick={(event) => {
              event.preventDefault();
              onDownload?.(artifact);
            }}
          >
            <File className="task-deliverable-icon" size={15} aria-hidden="true" />
            <span className="task-deliverable-copy">
              <strong>{artifact.name}</strong>
              <span>
                {formatBytes(artifact.sizeBytes)}
                {artifact.mediaType ? ` · ${artifact.mediaType}` : ""}
              </span>
            </span>
            <ArrowUpRight size={14} aria-hidden="true" />
          </a>
        </li>
      ))}
    </ul>
  );
}

/** Outputs only: Summary, Artifacts, Links, and the Result Markdown. */
export function TaskDeliverables({
  task,
  outputs,
  loaded,
  onOpenReport,
  onDownloadArtifact,
}: {
  readonly task: TaskRecord;
  readonly outputs: readonly TaskDeliverable[];
  readonly loaded: boolean;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
  readonly onDownloadArtifact?: (artifact: ArtifactMetadata) => void;
}) {
  const result = task.deliverable.result;
  const summary = task.deliverable.summary?.trim() ? task.deliverable.summary : null;
  const hasReport = hasResult(task);
  const isEmpty = outputs.length === 0 && task.deliverable.artifacts.length === 0 && !hasReport && !summary;

  return (
    <section className="task-deliverables" aria-label="交付物">
      <div className="task-section-head">
        <h3>交付物</h3>
        {hasReport ? (
          <button
            type="button"
            className="task-section-link view-result"
            data-report-trigger="true"
            onClick={() => onOpenReport(result?.markdown ?? "", result?.recordedAtMs ?? null)}
          >
            <FileText size={13} aria-hidden="true" />
            查看结果
          </button>
        ) : null}
      </div>
      {summary ? <p className="task-section-summary">{summary}</p> : null}
      <ArtifactList artifacts={task.deliverable.artifacts} onDownload={onDownloadArtifact} />
      {outputs.length > 0 ? (
        <ResourceList resources={outputs} ariaLabel="交付物列表" />
      ) : isEmpty && loaded ? (
        <p className="task-section-empty">暂无交付物。</p>
      ) : null}
    </section>
  );
}

/** Related references (e.g. linked Issues), kept cleanly separate from Deliverables. */
export function TaskRelatedResources({ related }: { readonly related: readonly TaskDeliverable[] }) {
  if (related.length === 0) return null;

  return (
    <details className="inline-related-resources" open={related.length <= 2}>
      <summary className="inline-task-desc-summary">
        <ChevronRight size={13} className="inline-task-desc-chevron" aria-hidden="true" />
        <span className="inline-task-desc-title">关联资源</span>
        <span className="inline-task-desc-preview tabular">{related.length} 项</span>
      </summary>
      <div className="inline-related-resources-body">
        <ResourceList resources={related} ariaLabel="关联资源列表" related />
      </div>
    </details>
  );
}
