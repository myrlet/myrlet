import { classifyHref } from "../../model/triage";
import type { TaskDeliverable } from "../../model/taskDeliverables";
import { OutputLink } from "./OutputLink";

export function TaskRelatedResources({ related }: { readonly related: readonly TaskDeliverable[] }) {
  if (related.length === 0) return null;
  return (
    <section className="context-section" aria-label="Related resources">
      <h3>Related resources <span className="tabular">{related.length}</span></h3>
      <div className="resource-group" data-related>
        <ul className="task-deliverable-list" aria-label="Related resources list">
          {related.map((item) => {
            const link = classifyHref(item.href, item.title);
            if (link === null) return null;
            return (
              <li key={item.href}>
                <OutputLink link={link} related />
              </li>
            );
          })}
        </ul>
      </div>
    </section>
  );
}
