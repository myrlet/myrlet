import fs from 'node:fs/promises';
import path from 'node:path';
import { escapeHtml } from './html.mjs';
import { publicDocHref, resolveLink } from './links.mjs';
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

function guideMarkdown(item, url, sourceToItem, { githubRepo, siteOrigin }) {
  // Resolve page-relative links from the guide, even in the standalone export.
  let inFence = false;
  return stripFrontmatter(item.rawMd).split('\n').map(line => {
    if (/^```/.test(line)) {
      inFence = !inFence;
      return line;
    }
    if (inFence) return line;
    return line.replace(/`[^`]*`|(\[[^\]]*\]\()([^)\s]+)/g, (match, label, href) => {
      if (!href) return match;
      const link = resolveLink(href, item, sourceToItem, githubRepo);
      if (link.external || href.startsWith('mailto:')) return label + link.href;
      if (siteOrigin) return label + new URL(link.href, url).href;
      if (href.startsWith('#')) return label + url + href;
      return label + path.posix.join('./docs', item.locale.output, link.href);
    });
  }).join('\n');
}

export async function writeSiteIndexes(siteDir, { allItems, localeItems, localeInfos, sourceToItem }, config) {
  const { siteOrigin, githubRepo } = config;
  const fullLines = ['# Myrlet', ''];
  const llmsLines = [
    '# Myrlet',
    '',
    '> Self-hosted task broker for coding agents across machines',
    '',
    `[Full guide text](${siteOrigin || '.'}/llms-full.txt)`,
    '',
    ...(siteOrigin ? [`- Website: ${siteOrigin}/`] : []),
    '- GitHub: https://github.com/myrlet/myrlet',
    '',
  ];

  for (const [name, items] of localeItems) {
    const info = localeInfos.get(name);
    fullLines.push(`## ${info.htmlLang}`, '');
    llmsLines.push(
      `## Published Guides${name === 'en' ? '' : ` (${info.languageName})`}`,
      ''
    );
    for (const item of items) {
      const url = publicDocHref(item, siteOrigin);
      const source = `${githubRepo}/${item.source}`;
      fullLines.push(
        '---', '',
        `Language: ${info.htmlLang}`,
        `Canonical: ${url}`,
        `Source: ${source}`, '',
        guideMarkdown(item, url, sourceToItem, config), ''
      );
      llmsLines.push(
        `- [${item.title}](${url}): ${item.summary} (source: ${source})`
      );
    }
    llmsLines.push('');
  }

  await fs.writeFile(path.join(siteDir, 'llms.txt'), llmsLines.join('\n'), 'utf8');
  await fs.writeFile(path.join(siteDir, 'llms-full.txt'), fullLines.join('\n'), 'utf8');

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
