import { ArrowUpRight, ChevronRight, CircleDot, File, FileText, GitCommitHorizontal, GitPullRequest, Link2 } from "lucide-react";
import { useMemo } from "react";

import type { TaskRecord } from "../../api/types";
import { isRelated, taskDeliverables, type TaskDeliverable } from "../../model/taskDeliverables";
import { hasResult } from "../../model/taskResult";

const presentation = {
  pullRequest: [GitPullRequest, "Pull Request"],
  issue: [CircleDot, "Issue"],
  commit: [GitCommitHorizontal, "Commit"],
  file: [File, "文件"],
  document: [FileText, "文档"],
  link: [Link2, "链接"],
} as const;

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

/** Outputs only: PRs, commits, files, documents, and report Markdown. */
export function TaskDeliverables({
  task,
  onOpenReport,
}: {
  readonly task: TaskRecord;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
}) {
  const { resultMarkdown, resultRecordedAtMs } = task;
  const outputs = useMemo(
    () => taskDeliverables(task).filter((item) => !isRelated(item)),
    [task],
  );
  const hasReport = hasResult(task);

  return (
    <section className="task-deliverables" aria-label="交付物">
      <div className="task-section-head">
        <h3>交付物</h3>
        {hasReport ? (
          <button
            type="button"
            className="task-section-link view-result"
            data-report-trigger="true"
            onClick={() => onOpenReport(resultMarkdown ?? "", resultRecordedAtMs)}
          >
            <FileText size={13} aria-hidden="true" />
            查看结果
          </button>
        ) : null}
      </div>
      {outputs.length > 0 ? (
        <ResourceList resources={outputs} ariaLabel="交付物列表" />
      ) : !hasReport ? (
        <p className="task-section-empty">暂无交付物。</p>
      ) : null}
    </section>
  );
}

/** Related references (e.g. linked Issues), kept cleanly separate from Deliverables. */
export function TaskRelatedResources({ task }: { readonly task: TaskRecord }) {
  const related = useMemo(
    () => taskDeliverables(task).filter((item) => isRelated(item)),
    [task],
  );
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
