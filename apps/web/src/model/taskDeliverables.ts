import type { TaskRecord } from "../api/types";
import { classifyHref, linkTitle, type LinkKind } from "./triage";

export type DeliverableKind = "pullRequest" | "issue" | "commit" | "file" | "document" | "link";

export interface TaskDeliverable {
  readonly kind: DeliverableKind;
  readonly href: string;
  readonly title: string;
  readonly source: "Deliverable Link" | "Task reference";
}

function deliverableKind(kind: LinkKind): DeliverableKind {
  switch (kind) {
    case "github_pr":
    case "pull_request": return "pullRequest";
    case "github_issue":
    case "issue": return "issue";
    case "commit": return "commit";
    case "file": return "file";
    case "document": return "document";
    case "external": return "link";
  }
}

/**
 * Collect explicitly registered Deliverable Links (outputs) and Task external
 * references (related). Never scrapes URLs out of Result Markdown prose.
 */
export function taskDeliverables(task: TaskRecord): readonly TaskDeliverable[] {
  const found: TaskDeliverable[] = [];
  const seen = new Set<string>();
  const add = (raw: string, title: string, source: TaskDeliverable["source"]): void => {
    const link = classifyHref(raw, title, "external", null);
    if (link === null || seen.has(link.url)) return;
    seen.add(link.url);
    found.push({
      kind: deliverableKind(link.kind),
      href: link.url,
      title: linkTitle(link),
      source,
    });
  };

  for (const link of task.deliverable.links) {
    add(link.url, link.title ?? "", "Deliverable Link");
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
  return item.source !== "Deliverable Link";
}
