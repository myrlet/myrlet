import type { TaskRecord } from "../api/types";
import { readReportLinks, safeHttpUrl } from "./reportFacts";
import { hasResultMarkdown } from "./taskResult";

export type DeliverableKind = "pullRequest" | "issue" | "commit" | "file" | "document" | "link";

export interface TaskDeliverable {
  readonly kind: DeliverableKind;
  readonly href: string;
  readonly title: string;
  readonly source: string;
  readonly status?: string;
}

function classify(href: string): DeliverableKind {
  const url = new URL(href);
  const path = url.pathname;
  if (/\/(?:pull|merge_requests)\/\d+\/?$/.test(path)) return "pullRequest";
  if (/\/issues\/\d+\/?$/.test(path)) return "issue";
  if (/\/commit\/[0-9a-f]{7,64}\/?$/i.test(path)) return "commit";
  if (/\.(?:md|pdf|docx?|odt)\/?$/i.test(path) || url.hostname === "docs.google.com") return "document";
  if (/\/blob\/|\/releases\/download\/|\.[a-z0-9]{1,8}$/i.test(path)) return "file";
  return "link";
}

function titleFor(href: string, supplied: string): string {
  const clean = supplied.trim().replace(/\s+/g, " ");
  if (clean && clean !== href && !/^(?:PR|MR|issue|commit|link|file|document)$/i.test(clean)) return clean;
  const url = new URL(href);
  const match = url.pathname.match(/\/(pull|merge_requests|issues)\/(\d+)\/?$/);
  if (match) return match[1] === "issues" ? `Issue #${match[2]}` : match[1] === "pull" ? `PR #${match[2]}` : `MR !${match[2]}`;
  const part = url.pathname.split("/").filter(Boolean).pop();
  if (classify(href) === "commit") return part!.slice(0, 12);
  return part || url.hostname;
}

/**
 * Collect resources explicitly linked in the Result or supplied with the Task.
 * A resource appearing in both uses the Result as its source.
 */
export function taskDeliverables(task: TaskRecord): readonly TaskDeliverable[] {
  const found: TaskDeliverable[] = [];
  const seen = new Set<string>();
  const add = (raw: string, title: string, source: string, status?: string): void => {
    const href = safeHttpUrl(raw);
    if (href === null || seen.has(href)) return;
    seen.add(href);
    found.push({
      kind: classify(href),
      href,
      title: titleFor(href, title),
      source,
      ...(status && {status}),
    });
  };

  // Explicit Deliverable Links are outputs the Harness registered, so they are added
  // first and win the dedupe against a link that merely appears in the Result text.
  for (const link of task.deliverable.links) {
    add(link.url, link.title ?? "", "Deliverable Link");
  }
  const result = task.deliverable.result?.markdown ?? null;
  if (result !== null && hasResultMarkdown(result)) {
    for (const link of readReportLinks(result)) add(link.url, link.label, "Harness Result", link.status);
  }
  for (const reference of task.task.externalReferences) {
    const trimmed = reference.trim();
    if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
      try {
        const value: unknown = JSON.parse(trimmed);
        if (value !== null && typeof value === "object" && !Array.isArray(value)) {
          const record = value as Record<string, unknown>;
          const href = [record.url, record.href, record.uri].find(
            (candidate): candidate is string => typeof candidate === "string",
          );
          const title = [record.title, record.name, record.label].find(
            (candidate): candidate is string => typeof candidate === "string",
          ) ?? "";
          if (href !== undefined) add(href, title, "Task reference");
          continue;
        }
      } catch {
        // Preserve literal external references as-is when they are not JSON.
      }
    }
    add(trimmed, "", "Task reference");
  }
  return found.sort((a, b) => Number(isRelated(a)) - Number(isRelated(b)));
}

export function isRelated(item: TaskDeliverable): boolean {
  // An explicitly registered Deliverable Link is an output, never a related reference.
  if (item.source === "Deliverable Link") return false;
  return item.kind === "issue" || item.source === "Task reference" || item.kind === "link";
}
