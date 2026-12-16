import {
  ArrowUpRight,
  CircleDot,
  File,
  FileArchive,
  FileSpreadsheet,
  FileText,
  GitCommitHorizontal,
  GitPullRequest,
  Link2,
} from "lucide-react";
import type { TaskDeliverable } from "../../model/taskDeliverables";
import { Tooltip } from "../../shared/ui/Tooltip";

const presentation = {
  pullRequest: [GitPullRequest, "Pull Request"],
  issue: [CircleDot, "Issue"],
  commit: [GitCommitHorizontal, "Commit"],
  file: [File, "File"],
  document: [FileText, "Document"],
  link: [Link2, "Link"],
} as const;

const SHEET_EXTS = new Set(["csv", "tsv", "xlsx", "xls", "parquet"]);

function fileIconFor(name: string) {
  const clean = name.split(/[?#]/)[0] ?? name;
  const dot = clean.lastIndexOf(".");
  const ext = dot >= 0 ? clean.slice(dot + 1).toLowerCase() : "";
  if (SHEET_EXTS.has(ext)) return FileSpreadsheet;
  if (ext === "zip" || ext === "tar" || ext === "gz") return FileArchive;
  return File;
}

function verifyLocalHref(href: string): URL | null {
  try {
    const url = new URL(href);
    return ["http:", "https:"].includes(url.protocol) ? url : null;
  } catch {
    return null;
  }
}

function ResourceList({ resources }: { resources: readonly TaskDeliverable[] }) {
  return (
    <div className="resource-group" data-related>
      <ul className="task-deliverable-list" aria-label="Related resources list">
        {resources.map((item) => {
          const [defaultIcon, kind] = presentation[item.kind];
          const url = verifyLocalHref(item.href);
          if (url === null) return null;
          const Icon = item.kind === "file" ? fileIconFor(item.title || url.pathname) : defaultIcon;
          const isRepo = /^(?:github\.com|gitlab\.com)$/i.test(url.hostname);
          const repo = isRepo ? url.pathname.split("/").slice(1, 3).join("/") : url.hostname;
          const label =
            item.kind === "pullRequest" && url.pathname.includes("/merge_requests/") ? "Merge Request" : kind;
          const titleNamesKind =
            (item.kind === "issue" && /^issue #\d+$/i.test(item.title)) ||
            (item.kind === "pullRequest" && /^(?:PR #|MR !)\d+$/i.test(item.title));
          return (
            <li key={item.href}>
              <Tooltip label={`${item.title} · ${item.href}`}>
                <a
                  className="task-deliverable"
                  href={item.href}
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  <Icon className="task-deliverable-icon" size={15} strokeWidth={1.75} aria-hidden="true" />
                  <span className="task-deliverable-copy">
                    <strong>{item.title}</strong>
                    <span>{titleNamesKind ? repo : `${label} · ${repo}`}</span>
                  </span>
                  <ArrowUpRight size={14} aria-hidden="true" />
                </a>
              </Tooltip>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

export function TaskRelatedResources({ related }: { readonly related: readonly TaskDeliverable[] }) {
  if (related.length === 0) return null;

  return (
    <section className="context-section" aria-label="Related resources">
      <h3>Related resources <span className="tabular">{related.length}</span></h3>
      <ResourceList resources={related} />
    </section>
  );
}
