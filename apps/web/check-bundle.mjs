import { readFileSync, readdirSync, statSync } from "node:fs";

// Count uncompressed Vite output. Report deferred styles separately so an
// eager import and a growing overall stylesheet are both visible in CI.
const html = readFileSync("dist/index.html", "utf8");
const files = readdirSync("dist/assets");
const bytes = name => statSync(`dist/assets/${name}`).size;
const sum = names => names.reduce((total, name) => total + bytes(name), 0);
const css = files.filter(name => name.endsWith(".css"));
const initialCss = css.filter(name => html.includes(`/assets/${name}`));
const initialJs = files.filter(name => name.endsWith(".js") && html.includes(`/assets/${name}`));
const entry = html.match(/<script\b[^>]*type="module"[^>]*src="\/assets\/([^"]+\.js)"/);
if (!entry || !initialCss.length) throw new Error("Missing Web entry assets");
console.log(`Entry CSS ${sum(initialCss)} bytes, all CSS ${sum(css)} bytes, entry JS ${bytes(entry[1])} bytes, initial JS including preloads ${sum(initialJs)} bytes`);
if (sum(initialCss) >= 75_000 || sum(initialJs) >= 300_000) {
  throw new Error("Keep initial CSS below 75 kB and initial JS including preloads below 300 kB");
}
// The workspace is now deferred; retain the old limits for returning operators.
const workspaceCss = css.filter(name => name.startsWith("AuthenticatedWorkspace-"));
const workspaceJs = files.find(name => name.startsWith("AuthenticatedWorkspace-") && name.endsWith(".js"));
if (!workspaceJs || sum([...initialCss, ...workspaceCss]) >= 220_000 || bytes(entry[1]) + bytes(workspaceJs) >= 400_000) {
  throw new Error("Keep workspace CSS below 220 kB and entry + workspace JS below 400 kB");
}
