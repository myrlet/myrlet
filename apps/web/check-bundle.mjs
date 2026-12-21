import { readFileSync, readdirSync, statSync } from "node:fs";

// Count uncompressed Vite output. Report deferred styles separately so an
// eager import and a growing overall stylesheet are both visible in CI.
const html = readFileSync("dist/index.html", "utf8");
const files = readdirSync("dist/assets");
const bytes = name => statSync(`dist/assets/${name}`).size;
const sum = names => names.reduce((total, name) => total + bytes(name), 0);
const css = files.filter(name => name.endsWith(".css"));
const initialCss = css.filter(name => html.includes(`/assets/${name}`));
const entry = html.match(/<script\b[^>]*type="module"[^>]*src="\/assets\/([^"]+\.js)"/);
if (!entry || !initialCss.length) throw new Error("Missing Web entry assets");
console.log(`Entry CSS ${sum(initialCss)} bytes, all CSS ${sum(css)} bytes, entry JS ${bytes(entry[1])} bytes`);
if (sum(initialCss) >= 220_000 || bytes(entry[1]) >= 400_000) {
  throw new Error("Keep initial CSS below 220 kB and the main JS chunk below 400 kB");
}
