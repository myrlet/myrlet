import { Button } from "./Button";
import "./json-viewer.css";
/**
 * JSON viewer: a supplied record as a collapsible,
 * syntax-highlighted tree, with per-branch folding and the copy action.
 *
 * Every row states a fact from the record; collapsing only hides a subtree, it
 * never rewrites or invents one. Copy always sends the complete, pretty-printed
 * JSON.
 */

import { useMemo, useState } from "react";
import { ChevronRight, ChevronsDownUp, ChevronsUpDown, Copy } from "lucide-react";

import { toggleIn } from "../toggleIn";
import type { JsonToken } from "./jsonTokens";
import { tokenizeJson } from "./jsonTokens";

type JsonValue = unknown;

interface JsonNode {
  readonly key: string | null;
  /** Array children show a bare index; object children show a quoted key. */
  readonly keyIsIndex: boolean;
  readonly value: JsonValue;
  readonly depth: number;
  /** Container nodes can be folded; leaves are wrapped. */
  readonly container: "object" | "array" | null;
  readonly children: readonly JsonNode[];
  /** Stable path, used as the fold key. */
  readonly path: string;
}

function buildNode(
  key: string | null,
  value: JsonValue,
  depth: number,
  path: string,
  keyIsIndex = false,
): JsonNode {
  if (Array.isArray(value)) {
    return {
      key,
      keyIsIndex,
      value,
      depth,
      container: "array",
      children: value.map((child, index) =>
        buildNode(String(index), child, depth + 1, `${path}/${index}`, true),
      ),
      path,
    };
  }
  if (value !== null && typeof value === "object") {
    const entries = Object.entries(value as Record<string, JsonValue>);
    return {
      key,
      keyIsIndex,
      value,
      depth,
      container: "object",
      children: entries.map(([childKey, child]) =>
        buildNode(childKey, child, depth + 1, `${path}/${childKey}`, false),
      ),
      path,
    };
  }
  return { key, keyIsIndex, value, depth, container: null, children: [], path };
}

/** Every container path except the root, i.e. what `Fold nested` collapses. */
function nestedContainerPaths(root: JsonNode): Set<string> {
  const paths = new Set<string>();
  const visit = (node: JsonNode): void => {
    if (node.container === null) {
      return;
    }
    for (const child of node.children) {
      if (child.children.length > 0) {
        paths.add(child.path);
        visit(child);
      }
    }
  };
  visit(root);
  return paths;
}

function TokenLine({ text }: { readonly text: string }) {
  const tokens = useMemo(() => tokenizeJson(text), [text]);
  return (
    <>
      {tokens.map((token: JsonToken, index: number) =>
        token.kind === "plain" ? (
          <span key={index}>{token.text}</span>
        ) : (
          <span key={index} className={`json-token json-${token.kind}`}>
            {token.text}
          </span>
        ),
      )}
    </>
  );
}

interface JsonRowProps {
  readonly node: JsonNode;
  readonly folded: ReadonlySet<string>;
  readonly onToggle: (path: string) => void;
}

function JsonRow({ node, folded, onToggle }: JsonRowProps) {
  // Reserve room for the key and value even when nesting exceeds the pane width.
  const indent = { paddingLeft: `min(33%, ${node.depth} * var(--json-indent) + var(--space-2))` };

  if (node.container === null) {
    const serialized = JSON.stringify(node.value) ?? "null";
    return (
      <div className="json-row" style={indent}>
        {node.key === null ? null : (
          <span className={node.keyIsIndex ? "json-index" : "json-key"}>
            {node.keyIsIndex ? node.key : JSON.stringify(node.key)}
          </span>
        )}
        {node.key === null ? null : <span className="json-punct">: </span>}
        <TokenLine text={serialized} />
      </div>
    );
  }

  const isFolded = folded.has(node.path);
  const open = node.container === "object" ? "{" : "[";
  const close = node.container === "object" ? "}" : "]";
  const size = node.children.length;
  const summary = node.container === "object" ? `${size} keys` : `${size} items`;

  // An empty container stays on its own line as `[]` / `{}`; splitting it into
  // an open and a close row would imply content that does not exist.
  if (size === 0) {
    return (
      <div className="json-row" style={indent}>
        {node.key === null ? null : (
          <span className={node.keyIsIndex ? "json-index" : "json-key"}>
            {node.keyIsIndex ? node.key : JSON.stringify(node.key)}
          </span>
        )}
        {node.key === null ? null : <span className="json-punct">: </span>}
        <span className="json-punct">{open}{close}</span>
      </div>
    );
  }

  return (
    <div className="json-branch">
      <div className="json-row" style={indent}>
        <button
          type="button"
          className="json-fold"
          aria-expanded={!isFolded}
          aria-label={`${isFolded ? "Expand" : "Collapse"} ${node.key ?? "root"}`}
          onClick={() => onToggle(node.path)}
          title={isFolded ? "Expand" : "Collapse"}
        >
          <ChevronRight
            size={11}
            strokeWidth={1.75}
            aria-hidden="true"
            className="json-fold-chevron"
            data-open={isFolded ? "false" : "true"}
          />
        </button>
        {node.key === null ? null : (
          <span className={node.keyIsIndex ? "json-index" : "json-key"}>
            {node.keyIsIndex ? node.key : JSON.stringify(node.key)}
          </span>
        )}
        {node.key === null ? null : <span className="json-punct">: </span>}
        <span className="json-punct">{open}</span>
        {isFolded ? (
          <>
            <span className="json-fold-summary">… {summary} </span>
            <span className="json-punct">{close}</span>
          </>
        ) : null}
      </div>
      {isFolded ? null : (
        <>
          {node.children.map((child) => (
            <JsonRow key={child.path} node={child} folded={folded} onToggle={onToggle} />
          ))}
          <div className="json-row" style={indent}>
            <span className="json-punct">{close}</span>
          </div>
        </>
      )}
    </div>
  );
}

export interface JsonViewerProps {
  readonly label: string;
  readonly value: unknown;
  readonly onCopyText: (label: string, text: string) => void;
}

export function JsonViewer({ value, onCopyText, label }: JsonViewerProps) {
  const root = useMemo(() => buildNode(null, value, 0, "root"), [value]);
  const [folded, setFolded] = useState<ReadonlySet<string>>(() => new Set());
  const nested = useMemo(() => nestedContainerPaths(root), [root]);
  const canExpand = folded.has(root.path) || [...nested].some(path => folded.has(path));

  const toggle = (path: string): void => {
    setFolded((current) => toggleIn(current, path));
  };

  const copy = (): void => {
    onCopyText(label, JSON.stringify(value, null, 2));
  };

  return (
    <section className="detail-section json-body" aria-label={label}>
      <div className="prompt-box-head">
        <h3 className="detail-section-title">{label}</h3>
        <span className="header-spacer" />
        <div className="json-controls">
          {(nested.size > 0 || canExpand) && (
            <Button
              size="sm" variant="ghost"
              onClick={() => setFolded(canExpand ? new Set() : nested)}
              title={canExpand ? "Expand every branch" : "Collapse every nested branch"}
            >
              {canExpand ? <ChevronsUpDown size={13} aria-hidden /> : <ChevronsDownUp size={13} aria-hidden />}
              <span>{canExpand ? "Expand all" : "Fold nested"}</span>
            </Button>
          )}
          <Button
            size="sm" variant="ghost"
            onClick={copy}
            title={`Copy the full ${label}`}
          >
            <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>Copy JSON</span>
          </Button>
        </div>
      </div>
      <div className="json-tree" aria-label={`${label} tree`} tabIndex={0}>
        <JsonRow node={root} folded={folded} onToggle={toggle} />
      </div>
    </section>
  );
}
