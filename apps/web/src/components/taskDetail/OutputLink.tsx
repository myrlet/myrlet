import { ArrowUpRight, CircleDot, GitPullRequest, Link } from "lucide-react";
import { linkSource, type ClassifiedLink } from "../../model/triage";

export function OutputLink({ link, compact = false }: { link: ClassifiedLink; compact?: boolean }) {
  const pr = link.kind === "github_pr";
  const Icon = pr ? GitPullRequest : link.kind === "github_issue" ? CircleDot : Link;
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
        {!compact && link.kind === "github_issue" && <span className="visually-hidden"> · Open issue</span>}
      </span>
      <ArrowUpRight size={12} />
    </a>
  );
}
