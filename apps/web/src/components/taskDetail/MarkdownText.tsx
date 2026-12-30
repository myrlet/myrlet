import { lazy, memo, Suspense } from "react";
import type { ResultMarkdownProps } from "../ResultMarkdown";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

// Keep the renderer out of the canvas bundle and avoid reparsing long messages on each page append.
export const MarkdownText = memo(function MarkdownText(props: ResultMarkdownProps) {
  return (
    <Suspense
      fallback={
        <span className="flex flex-col gap-2 py-1" role="status" aria-label="Loading text">
          <span className="skeleton-line" data-width="68%" />
          <span className="skeleton-line" data-width="45%" />
        </span>
      }
    >
      <ResultMarkdown {...props} />
    </Suspense>
  );
});
