import { lazy, memo, Suspense } from "react";
import type { ResultMarkdownProps } from "../ResultMarkdown";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

// Keep the renderer out of the canvas bundle and avoid reparsing long messages on each page append.
export const MarkdownText = memo(function MarkdownText(props: ResultMarkdownProps) {
  return (
    <Suspense
      fallback={
        <span className="text-muted" role="status">
          Loading text…
        </span>
      }
    >
      <ResultMarkdown {...props} />
    </Suspense>
  );
});
