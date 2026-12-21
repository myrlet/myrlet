import { readFileSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";

const files = ts.sys.readDirectory("src", [".css"], undefined, undefined);
const definitions = new Set();
const uses = new Map();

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

if (missing.length) {
  for (const [name, locations] of missing) {
    console.error(`${name} is used but never defined: ${locations.join(", ")}`);
  }
  process.exitCode = 1;
}
