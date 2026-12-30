import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { MarkdownText } from "../taskDetail/MarkdownText";

export function ChatBody({ reveal, markdown, renderText, onToggle }: {
  reveal: boolean;
  markdown: string;
  renderText: (text: string) => ReactNode;
  onToggle: () => void;
}) {
  const id = useId();
  const body = useRef<HTMLDivElement>(null);
  const [long, setLong] = useState(false);
  const [expanded, setExpanded] = useState(false);
  useLayoutEffect(() => {
    const node = body.current!;
    if (typeof ResizeObserver === "undefined") return;
    // Observe the unclamped contents, including lazy Markdown and font reflow.
    const observer = new ResizeObserver(() => {
      setLong(node.offsetHeight > 2 * parseFloat(getComputedStyle(node).lineHeight) + 1);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  return <>
    <div id={id} className="chat-prose" data-folded={long && !reveal && !expanded || undefined}
      onFocus={event => {
        if (event.target.getBoundingClientRect().bottom > event.currentTarget.getBoundingClientRect().bottom) {
          onToggle();
          setExpanded(true);
        }
      }}>
      <div ref={body}><MarkdownText compactGitHubLinks markdown={markdown} renderText={renderText} /></div>
    </div>
    {long && !reveal && <button type="button" className="chat-link chat-toggle" aria-controls={id} aria-expanded={expanded}
      onClick={() => { onToggle(); setExpanded(!expanded); }}>{expanded ? "Show less" : "Show more"}</button>}
  </>;
}
