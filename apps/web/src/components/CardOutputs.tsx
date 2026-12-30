import { useDispatchSelector } from "../state/DispatchContext";
import { prKey } from "../model/dispatch";
import { GitPullRequest, Paperclip } from "lucide-react";
import type { TaskPresentation } from "../model/taskPresentation";
import { linkSource, type ClassifiedLink } from "../model/triage";
import { Popover } from "../shared/ui/Popover";
import { OutputLink } from "./taskDetail/OutputLink";

const numberLabel = (link: ClassifiedLink) => link.shortLabel.replace(/^PR /, "");

/** Multiple registrations can reference the same PR. */
export function CardPullRequests({ links, limit, compactReview }: {
  links: readonly ClassifiedLink[]; limit: number; compactReview?: boolean;
}) {
  const reviews = useDispatchSelector((s) => s.reviews);
  const seen = new Set<string>();
  const prs = links.filter(link => {
    if (link.kind !== "github_pr") return false;
    const key = prKey(link);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
  if (!prs.length) return null;
  // Reserve space for the PR mark, overflow count and the adjacent card actions.
  const budget = limit === 4 ? 20 : 10;
  let used = 0;
  let visible = 0;
  for (const link of prs.slice(0, limit)) {
    used += numberLabel(link).length + 1;
    if (visible && used > budget) break;
    visible++;
  }
  return (
    <span className="card-prs tabular" role="group" aria-label="Pull requests"
      onPointerDown={event => event.stopPropagation()} onClick={event => event.stopPropagation()}>
      {prs.slice(0, visible).map((link, i) => {
        const review = reviews.get(prKey(link));
        const reviewLabel = compactReview ? review?.label.replace(/ (reviewing|rework)$/, "") : review?.label;
        const detail = [linkSource(link), review?.label, review?.sourceRound && `Reported in Round ${review.sourceRound}`].filter(Boolean).join(" · ");
        return (
        <a key={link.id} href={link.url} target="_blank" rel="noopener noreferrer"
          aria-label={`Open PR ${link.fullLabel}`} aria-description={detail || undefined}
          title={[link.fullLabel, detail, link.url].filter(Boolean).join(" · ")}>
          {i === 0 && <GitPullRequest size={13} aria-hidden />}
          {numberLabel(link)}
          {review && <span className="review-label" data-cap={review.label === "R3 cap" || undefined}> · {reviewLabel}</span>}
        </a>
        );
      })}
      <RemainingLinks links={prs} visible={visible} label="Pull requests" />
    </span>
  );
}

function RemainingLinks({ links, visible, label }: {
  links: readonly ClassifiedLink[]; visible: number; label: string;
}) {
  if (links.length <= visible) return null;
  return (
    <Popover label={label} className="card-link-list" trigger={
      <button type="button" className="card-more-links" aria-label={`Show all ${links.length} ${label.toLowerCase()}`}
        onPointerDown={event => event.stopPropagation()} onClick={event => event.stopPropagation()}>
        +{links.length - visible}
      </button>
    }>
      {links.map(link => <OutputLink key={link.id} link={link} />)}
    </Popover>
  );
}

export function CardOutputs({ model, expanded }: { model: TaskPresentation; expanded: boolean }) {
  const { links, totalArtifacts, imageCount, firstArtifact } = model;
  const other = links.filter(link => link.kind !== "github_pr");
  const mixed = other.length > 0 && totalArtifacts > 0 && other.length !== links.length;
  const files = `${totalArtifacts} ${totalArtifacts === 1 ? "file" : "files"}` + (imageCount ? ` (${imageCount} img)` : "");
  const limit = expanded ? 4 : 2;
  const single = expanded && links.length === 1 && links[0].kind === "github_pr" && !totalArtifacts ? links[0] : null;
  return (
    <div className="triage-line card-outputs">
      <CardPullRequests links={links} limit={mixed ? limit / 2 : limit} />
      {single?.title && single.title !== single.shortLabel && single.title !== model.title && (
        <span className="truncate" title={single.title}>{single.title}</span>
      )}
      {other.length > 0 && <OutputLink compact link={other[0]} />}
      <RemainingLinks links={other} visible={1} label="Other links" />
      {totalArtifacts > 0 && (
        <span className="triage-chip card-files" data-compact={mixed || undefined}
          title={firstArtifact ? `${files} · ${firstArtifact}` : files}>
          <Paperclip size={12} aria-hidden />
          {mixed ? (
            <><span aria-hidden>{totalArtifacts}</span><span className="visually-hidden">{files}</span></>
          ) : expanded && firstArtifact ? (
            <><span className="truncate">{firstArtifact}</span>
              {totalArtifacts > 1 && ` +${totalArtifacts - 1}`}
              {imageCount > 0 && ` (${imageCount} img)`}</>
          ) : <span className="truncate">{files}</span>}
        </span>
      )}
    </div>
  );
}
