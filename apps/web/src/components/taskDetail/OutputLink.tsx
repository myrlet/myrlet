import {
  ArrowUpRight,
  CircleDot,
  File,
  FileArchive,
  FileSpreadsheet,
  FileText,
  GitCommitHorizontal,
  GitPullRequest,
  Link,
  Link2,
} from "lucide-react";
import { artifactExtension } from "./artifacts";
import {
  linkKindLabel,
  linkRepoLabel,
  linkSource,
  linkTitle,
  type ClassifiedLink,
  type LinkKind,
} from "../../model/triage";
import { Tooltip } from "../../shared/ui/Tooltip";

const SHEET_EXTS = new Set(["csv", "tsv", "xlsx", "xls", "parquet"]);

function iconFor(link: ClassifiedLink) {
  const kind: LinkKind = link.kind;
  if (kind === "github_pr" || kind === "pull_request") return GitPullRequest;
  if (kind === "github_issue" || kind === "issue") return CircleDot;
  if (kind === "commit") return GitCommitHorizontal;
  if (kind === "document") return FileText;
  if (kind === "file") {
    const ext = artifactExtension(linkTitle(link));
    if (SHEET_EXTS.has(ext)) return FileSpreadsheet;
    if (ext === "zip" || ext === "tar" || ext === "gz") return FileArchive;
    return File;
  }
  return Link2;
}

function RelatedLink({ link }: { link: ClassifiedLink }) {
  const Icon = iconFor(link);
  const title = linkTitle(link);
  const repo = linkRepoLabel(link);
  const label = linkKindLabel(link);
  const titleNamesKind =
    ((link.kind === "github_issue" || link.kind === "issue") && /^issue #\d+$/i.test(title)) ||
    ((link.kind === "github_pr" || link.kind === "pull_request") && /^(?:PR #|MR !)\d+$/i.test(title));
  return (
    <Tooltip label={`${title} · ${link.url}`}>
      <a
        className="task-deliverable"
        href={link.url}
        target="_blank"
        rel="noopener noreferrer"
      >
        <Icon className="task-deliverable-icon" size={15} strokeWidth={1.75} aria-hidden="true" />
        <span className="task-deliverable-copy">
          <strong>{title}</strong>
          <span>{titleNamesKind ? repo : `${label} · ${repo}`}</span>
        </span>
        <ArrowUpRight size={14} aria-hidden="true" />
      </a>
    </Tooltip>
  );
}

export function OutputLink({
  link,
  compact = false,
  related = false,
}: {
  link: ClassifiedLink;
  compact?: boolean;
  related?: boolean;
}) {
  if (related) return <RelatedLink link={link} />;
  const pr = link.kind === "github_pr" || link.kind === "pull_request";
  const issue = link.kind === "github_issue" || link.kind === "issue";
  const Icon = pr ? GitPullRequest : issue ? CircleDot : Link;
  return (
    <a
      href={link.url}
      target="_blank"
      rel="noopener noreferrer"
      className="triage-chip output-link"
      data-pr={pr || undefined}
      aria-description={linkSource(link)}
      title={[link.title, linkSource(link), link.url].filter(Boolean).join(" · ")}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      <Icon size={13} />
      <span className="truncate">
        {compact ? link.shortLabel : link.fullLabel}
        {!compact && pr && <span className="visually-hidden"> · Open PR</span>}
        {!compact && issue && <span className="visually-hidden"> · Open issue</span>}
      </span>
      <ArrowUpRight size={12} />
    </a>
  );
}
