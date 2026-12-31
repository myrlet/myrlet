#!/usr/bin/env node
/**
 * Zero-dependency directory-driven static docs builder for Myrlet.
 * Discovers Markdown files from directories configured in site/docs-config.json
 * (only docs/guides/ is publishable), validates guide links and anchors, and
 * compiles them into site/docs/*.html plus public site indexes.
 */
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { readMarkSprite } from './docs-builder/chrome.mjs';
import { readConfig } from './docs-builder/config.mjs';
import { discoverGuides } from './docs-builder/guides.mjs';
import { searchEntry, writeSearchIndexes, writeSiteIndexes } from './docs-builder/indexes.mjs';
import { resolveLink, validateGuideLinks } from './docs-builder/links.mjs';
import { validateLocales } from './docs-builder/locales.mjs';
import { renderMarkdown } from './docs-builder/markdown.mjs';
import { buildPageHtml } from './docs-builder/page.mjs';

const siteDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(siteDir, '..');
const outDir = path.join(siteDir, 'docs');
const config = await readConfig(siteDir);
const markSprite = await readMarkSprite(repoRoot);
const guides = await discoverGuides(repoRoot, config);
await validateLocales(repoRoot, guides);
await validateGuideLinks(repoRoot, guides);

// Clean and rebuild output directory so removed docs disappear automatically
await fs.rm(outDir, { recursive: true, force: true });
await fs.mkdir(outDir, { recursive: true });

const { allItems, localeInfos, sourceToItem } = guides;
const localeSearchPages = new Map([...localeInfos.keys()].map((name) => [name, []]));

for (const item of allItems) {
  const page = renderMarkdown(item, href => resolveLink(href, item, sourceToItem, config.githubRepo));
  const html = buildPageHtml(item, page, guides, config, markSprite);
  const targetDir = item.locale.output ? path.join(outDir, item.locale.output) : outDir;
  await fs.mkdir(targetDir, { recursive: true });
  await fs.writeFile(path.join(targetDir, `${item.slug}.html`), html, 'utf8');
  localeSearchPages.get(item.locale.name).push(searchEntry(item, page.toc));
}

await writeSearchIndexes(outDir, localeInfos, localeSearchPages);
await writeSiteIndexes(siteDir, guides, config);

console.log(
  `Built ${allItems.length} guide pages across ${localeInfos.size} locale(s) into site/docs/ and generated site/llms.txt, site/llms-full.txt, site/sitemap.xml, site/robots.txt`
);
