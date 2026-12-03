import { ArrowUpRight, CircleDot, File, FileText, GitCommitHorizontal, GitPullRequest, Link2 } from "lucide-react";
import { useMemo } from "react";

import type { TaskRecord } from "../../api/types";
import { isRelated, taskDeliverables } from "../../model/taskDeliverables";

const presentation = {
  pullRequest: [GitPullRequest, "Pull request"], issue: [CircleDot, "Issue"],
  commit: [GitCommitHorizontal, "Commit"], file: [File, "File"],
  document: [FileText, "Document"], link: [Link2, "URL"],
} as const;

export function TaskDeliverables({ task, onOpenReport }: {
  readonly task: TaskRecord;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
}) {
  const {resultMarkdown, resultRecordedAtMs} = task;
  const items = useMemo(() => taskDeliverables(task), [task]);
  return (
    <section className="task-deliverables" aria-label="Deliverables">
      <div className="task-section-head">
        <h3>Deliverables</h3>
        {resultMarkdown?.trim() && <button type="button" className="task-section-link view-result" data-report-trigger="true"
          onClick={() => onOpenReport(resultMarkdown, resultRecordedAtMs)}><FileText size={13} aria-hidden="true" />View Result</button>}
      </div>
      {items.length > 0 ? <ul className="task-deliverable-list">
        {items.map(item => {
          const [Icon, type] = presentation[item.kind];
          const url = new URL(item.href);
          const label = item.kind === "pullRequest" && url.pathname.includes("/merge_requests/") ? "Merge request" : type;
          return <li key={item.href}>
            <a className="task-deliverable" href={item.href} target="_blank" rel="noopener noreferrer" title={item.href}>
              <Icon className="task-deliverable-icon" size={15} aria-hidden="true" />
              <span className="task-deliverable-copy"><strong>{item.title}</strong>
                <span>{isRelated(item) ? "Related · " : ""}{label} · {url.hostname}</span></span>
              <ArrowUpRight size={14} aria-hidden="true" />
            </a>
          </li>;
        })}
      </ul> : !resultMarkdown?.trim() && <p className="task-section-empty">暂无交付物或关联资源。</p>}
    </section>
  );
}
