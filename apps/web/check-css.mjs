import { readFileSync } from "node:fs";
import ts from "typescript";

const files = ts.sys.readDirectory("src", [".css"], undefined, undefined);
const definitions = new Set();
const uses = new Map();
const violations = [];

for (const file of files) {
  const source = readFileSync(file, "utf8");
  for (const name of source.matchAll(/(--[\w-]+)\s*:/g)) definitions.add(name[1]);
  for (const match of source.matchAll(/var\((--[\w-]+)/g)) {
    const name = match[1];
    const line = source.slice(0, match.index).split("\n").length;
    const entries = uses.get(name) ?? [];
    entries.push(`${file}:${line}`);
    uses.set(name, entries);
  }

  // Architectural guardrails:
  // 1. Only Tailwind v4 standard 4 layers (theme, base, components, utilities) are allowed.
  for (const match of source.matchAll(/@layer\s+(legacy|panels|surfaces)\b/g)) {
    const line = source.slice(0, match.index).split("\n").length;
    violations.push(`${file}:${line}: forbidden cascade layer "${match[1]}" (use theme/base/components/utilities)`);
  }
  // 2. Cross-tree root/body :has() selectors are forbidden; use explicit host data-* attributes.
  for (const match of source.matchAll(/(?:^|[\s,+~>])(body|:root):has\(/gm)) {
    const line = source.slice(0, match.index).split("\n").length;
    violations.push(`${file}:${line}: forbidden cross-tree selector "${match[1]}:has(" (use host data-* attribute)`);
  }
  // 3. Global and lazy CSS entries must assign imports to a layer.
  // Tailwind itself establishes the layer order.
  for (const match of source.matchAll(/^[ \t]*@import\s+["']([^"']+)["']([^;]*);/gm)) {
    const [, target, rest] = match;
    if (file === "src/styles/app.css" && target === "./tailwind.css") continue;
    if (file === "src/styles/tailwind.css" && target === "tailwindcss") continue;
    if (!/\blayer\((?:theme|base|components|utilities)\)/.test(rest)) {
      const line = source.slice(0, match.index).split("\n").length;
      violations.push(`${file}:${line}: unlayered @import "${target}"`);
    }
  }
  // 4. @media viewport width breakpoints must use the 4 standard tiers (640, 768, 1024, 1280).
  const allowedWidths = new Set(["640", "768", "1024", "1280"]);
  for (const [idx, lineText] of source.split("\n").entries()) {
    if (!lineText.includes("@media")) continue;
    for (const m of lineText.matchAll(/(?:(?:max|min)-width:\s*|width\s*[<>]=?\s*)(\d+)px/g)) {
      if (!allowedWidths.has(m[1])) {
        violations.push(`${file}:${idx + 1}: non-standard @media width "${m[1]}px" (use 640/768/1024/1280px)`);
      }
    }
  }
  // 5. Files wrapped in a top-level @layer components { ... } must never close that layer early.
  if (/^\s*@layer\s+components\s*\{/.test(source)) {
    let depth = 0;
    const stripped = source.replace(/\/\*[\s\S]*?\*\//g, "");
    const lines = stripped.split("\n");
    for (let i = 0; i < lines.length; i++) {
      depth += (lines[i].match(/\{/g) ?? []).length - (lines[i].match(/\}/g) ?? []).length;
      if (depth === 0 && i < lines.length - 1 && lines.slice(i + 1).some((l) => l.trim() !== "")) {
        violations.push(`${file}:${i + 1}: @layer components closed early before end of file`);
        break;
      }
    }
  }
}

// These variables are intentionally supplied by inline styles or by the
// browser at runtime rather than by the shared token sheet.
const runtimeVariables = new Set([
  "--available-width",
  "--activity-top",
  "--finder-height",
  "--tile-height",
  "--transform-origin",
]);

const missing = [...uses.entries()]
  .filter(([name]) => !definitions.has(name) && !runtimeVariables.has(name))
  .sort(([a], [b]) => a.localeCompare(b));

for (const [name, locations] of missing) {
  violations.push(`${name} is used but never defined: ${locations.join(", ")}`);
}

if (violations.length) {
  for (const msg of violations) console.error(msg);
  process.exitCode = 1;
}
