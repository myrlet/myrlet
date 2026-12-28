import fs from 'node:fs/promises';
import path from 'node:path';
import { escapeHtml } from './html.mjs';
import { publicDocHref } from './links.mjs';
import { stripFrontmatter } from './source.mjs';

// Flatten Markdown into searchable plain text while keeping code samples.
function plainTextMarkdown(rawMd) {
  return stripFrontmatter(rawMd)
    .replace(/\r\n/g, '\n')
    .replace(/^```[\w-]*\s*$/gm, ' ')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/`/g, '')
    .replace(/^#{1,6}\s+/gm, ' ')
    .replace(/[*~|]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

export function searchEntry(item, toc) {
  return {
    slug: item.slug,
    title: item.title,
    section: item.section,
    summary: item.summary,
    headings: toc.map((heading) => ({ id: heading.id, text: heading.text })),
    text: plainTextMarkdown(item.rawMd),
  };
}

// Each locale publishes its own index so search never mixes languages.
export async function writeSearchIndexes(outDir, localeInfos, localeSearchPages) {
  for (const [name, pages] of localeSearchPages) {
    const info = localeInfos.get(name);
    const targetDir = info.output ? path.join(outDir, info.output) : outDir;
    await fs.mkdir(targetDir, { recursive: true });
    await fs.writeFile(
      path.join(targetDir, 'search-index.json'),
      `${JSON.stringify({ locale: name, htmlLang: info.htmlLang, pages })}\n`,
      'utf8'
    );
  }
}

export async function writeSiteIndexes(siteDir, { allItems, localeItems, localeInfos }, config) {
  const { siteOrigin, githubRepo } = config;
  const llmsLines = [
    '# Myrlet',
    '',
    '> Open-source, self-hosted Rust coordination bus connecting local CLI harnesses (Claude Code, Codex, Pi, and ACP) and self-driven cloud AI bots via Workers, Remote MCP (Streamable HTTP + OAuth 2.1), and CLI. Zero-LLM Hub, non-invasive native harnesses, Space Chat, shared Board/Memory documents, Roles, and Outbound Webhooks.',
    '',
    ...(siteOrigin ? [`- Website: ${siteOrigin}/`] : []),
    '- GitHub: https://github.com/myrlet/myrlet',
    '',
  ];

  for (const [name, items] of localeItems) {
    const info = localeInfos.get(name);
    llmsLines.push(
      `## Published Guides${name === 'en' ? '' : ` (${info.languageName})`}`,
      ''
    );
    for (const item of items) {
      llmsLines.push(
        `- [${item.title}](${publicDocHref(item, siteOrigin)}): ${item.summary} (source: ${githubRepo}/${item.source})`
      );
    }
    llmsLines.push('');
  }

  await fs.writeFile(path.join(siteDir, 'llms.txt'), llmsLines.join('\n'), 'utf8');

  const sitemapUrls = [
    ...(siteOrigin ? [`${siteOrigin}/`] : []),
    ...allItems.map((item) => publicDocHref(item, siteOrigin)),
  ].filter((href) => href.startsWith('http://') || href.startsWith('https://'));

  const sitemapXml = [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
    ...sitemapUrls.map((href) => `  <url><loc>${escapeHtml(href)}</loc></url>`),
    '</urlset>',
    '',
  ].join('\n');
  await fs.writeFile(path.join(siteDir, 'sitemap.xml'), sitemapXml, 'utf8');

  const robotsTxt = [
    'User-agent: *',
    'Allow: /',
    ...(siteOrigin ? [`Sitemap: ${siteOrigin}/sitemap.xml`] : []),
    '',
  ].join('\n');
  await fs.writeFile(path.join(siteDir, 'robots.txt'), robotsTxt, 'utf8');
}
