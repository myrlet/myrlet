#!/usr/bin/env node
/**
 * Zero-dependency directory-driven static docs builder for Myrlet.
 * Discovers Markdown files from directories configured in site/docs-config.json
 * (only docs/guides/ is publishable), validates guide links and anchors, and
 * compiles them into site/docs/*.html plus site/llms.txt.
 */
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');
const outDir = path.join(__dirname, 'docs');

const config = JSON.parse(
  await fs.readFile(path.join(__dirname, 'docs-config.json'), 'utf8')
);

/*
 * Inline the ant mark once per page as an SVG symbol. The path inherits
 * `currentColor`, so switching themes recolors it without a second request
 * and without the invisible-logo flash caused by swapped background images.
 */
const brandSvg = await fs.readFile(
  path.join(repoRoot, 'assets/brand/myrlet-mark.svg'),
  'utf8'
);
const brandPath = brandSvg.match(/<path[^>]*\sd="([^"]+)"/)?.[1];
if (!brandPath) throw new Error('Could not read the Myrlet brand mark path');

const markSprite = `  <svg class="svg-sprite" aria-hidden="true" focusable="false">
    <symbol id="myrlet-mark" viewBox="170 110 684 804">
      <path fill="currentColor" fill-rule="evenodd" d="${brandPath}"/>
    </symbol>
  </svg>`;

function brandMark(size) {
  return `<svg class="brand-mark brand-mark-${size}" viewBox="0 0 684 804" aria-hidden="true" focusable="false"><use href="#myrlet-mark"></use></svg>`;
}

/*
 * Shared public-site appearance contract. Keep these snippets in sync with
 * site/index.html: the inline script resolves the stored preference before
 * first paint, and theme.js wires the segmented control.
 */
const themeInitScript = `  <script>
    (() => {
      const root = document.documentElement;
      const key = 'myrlet.theme';
      let preference = 'system';
      try {
        const stored = window.localStorage.getItem(key);
        if (stored === 'system' || stored === 'light' || stored === 'dark') preference = stored;
      } catch {}
      const dark = typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: dark)').matches;
      root.dataset.theme = preference === 'system' ? (dark ? 'dark' : 'light') : preference;
      root.dataset.themePreference = preference;
    })();
  </script>`;

const themeSegmentHtml = `        <div class="theme-segment" role="group" aria-label="Color theme">
          <button type="button" class="theme-segment-btn" data-theme-choice="system" aria-label="Follow the system color theme" title="System" aria-pressed="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8M12 17v4"/></svg>
          </button>
          <button type="button" class="theme-segment-btn" data-theme-choice="light" aria-label="Use the light color theme" title="Light" aria-pressed="false">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"/></svg>
          </button>
          <button type="button" class="theme-segment-btn" data-theme-choice="dark" aria-label="Use the dark color theme" title="Dark" aria-pressed="false">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>
          </button>
        </div>`;

const themeControllerScript = `  <script>
    (() => {
      const storageKey = 'myrlet.theme';
      const root = document.documentElement;
      const media = window.matchMedia('(prefers-color-scheme: dark)');
      const buttons = Array.from(document.querySelectorAll('[data-theme-choice]'));
      const valid = ['system', 'light', 'dark'];
      let preference = valid.includes(root.dataset.themePreference) ? root.dataset.themePreference : 'system';

      function apply() {
        const dark = preference === 'system' ? media.matches : preference === 'dark';
        root.dataset.theme = dark ? 'dark' : 'light';
        root.dataset.themePreference = preference;
        buttons.forEach((button) => {
          button.setAttribute('aria-pressed', String(button.dataset.themeChoice === preference));
        });
      }

      function select(next) {
        if (!valid.includes(next)) return;
        preference = next;
        try { window.localStorage.setItem(storageKey, next); } catch {}
        apply();
      }

      buttons.forEach((button) => {
        button.addEventListener('click', () => select(button.dataset.themeChoice));
      });

      const onSystemChange = () => { if (preference === 'system') apply(); };
      if (typeof media.addEventListener === 'function') media.addEventListener('change', onSystemChange);
      else if (typeof media.addListener === 'function') media.addListener(onSystemChange);

      window.addEventListener('storage', (event) => {
        if (event.key !== storageKey) return;
        try { preference = window.localStorage.getItem(storageKey) || 'system'; } catch { preference = 'system'; }
        if (!valid.includes(preference)) preference = 'system';
        apply();
      });

      apply();
    })();
  </script>`;
// The website has exactly one publishable source. Reject any configuration that
// tries to publish internal documentation.
const PUBLISH_ROOT = 'docs/guides';
for (const section of config.sections) {
  const dir = path.posix.normalize(section.dir.replace(/\\/g, '/'));
  if (dir !== PUBLISH_ROOT && !dir.startsWith(`${PUBLISH_ROOT}/`)) {
    throw new Error(
      `Publication allowlist violation: section "${section.title}" points at "${section.dir}", but only ${PUBLISH_ROOT}/ may be published.`
    );
  }
}

function escapeHtml(str) {
  return str
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

// Inline text is HTML-escaped before links are parsed, so a captured URL is already
// entity-encoded. Decode it before resolving, then escape the final href exactly once.
function unescapeHtml(str) {
  return str
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');
}

function slugify(text) {
  return text
    .toLowerCase()
    .replace(/<[^>]+>/g, '')
    .replace(/[`*_~]/g, '')
    .replace(/[^a-z0-9\s-]/g, '')
    .trim()
    .replace(/\s+/g, '-');
}

function stripFrontmatter(md) {
  if (!md.startsWith('---\n')) return md;
  const end = md.indexOf('\n---\n', 4);
  if (end === -1) return md;
  return md.slice(end + 5).trimStart();
}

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
    .replace(/[*_~>|]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

// GitHub's heading slugger, used for links that resolve to a repository
// document instead of a generated guide page (GitHub preserves underscores).
function githubSlugify(text) {
  return text
    .toLowerCase()
    .replace(/<[^>]+>/g, '')
    .replace(/[`*]/g, '')
    .replace(/[^\p{L}\p{N}\s_-]/gu, '')
    .trim()
    .replace(/\s+/g, '-');
}

// Heading ids exactly as renderBlocks assigns them, for anchor validation.
function headingIds(rawMd, slugFn = slugify) {
  const lines = stripFrontmatter(rawMd).replace(/\r\n/g, '\n').split('\n');
  const used = new Map();
  const ids = new Set();
  let inFence = false;
  for (const line of lines) {
    if (/^```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const match = line.match(/^(#{1,4})\s+(.+)$/);
    if (!match) continue;
    const base = slugFn(match[2].trim());
    const count = used.get(base) || 0;
    used.set(base, count + 1);
    ids.add(count === 0 ? base : `${base}-${count}`);
  }
  return ids;
}

function markdownLinks(rawMd) {
  const withoutFences = stripFrontmatter(rawMd).replace(/^```[\s\S]*?^```/gm, '');
  const withoutInlineCode = withoutFences.replace(/`[^`\n]*`/g, '');
  const links = [];
  for (const match of withoutInlineCode.matchAll(/\[[^\]]*\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g)) {
    links.push(match[1]);
  }
  return links;
}

function extractTitleAndSummary(rawMd, fallbackName) {
  const md = stripFrontmatter(rawMd).replace(/\r\n/g, '\n');
  const lines = md.split('\n');
  let title = fallbackName.replace(/\.md$/i, '').replace(/[-_]+/g, ' ');
  let summary = '';

  for (const line of lines) {
    const h1 = line.match(/^#\s+(.+)$/);
    if (h1) {
      title = h1[1].trim().replace(/`([^`]+)`/g, '$1');
      continue;
    }
    const trimmed = line.trim();
    if (!summary && trimmed && !trimmed.startsWith('#') && !trimmed.startsWith('>') && !trimmed.startsWith('```') && !trimmed.startsWith('|')) {
      summary = trimmed
        .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
        .replace(/[`*_]/g, '');
      break;
    }
  }
  return { title, summary: summary || `${title} documentation for Myrlet.` };
}

async function listMarkdownFiles(absDir, relPrefix = '', recursive = false) {
  const entries = await fs.readdir(absDir, { withFileTypes: true });
  const results = [];
  for (const entry of entries) {
    const rel = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
    const full = path.join(absDir, entry.name);
    if (entry.isDirectory() && recursive) {
      results.push(...(await listMarkdownFiles(full, rel, true)));
    } else if (entry.isFile() && entry.name.endsWith('.md')) {
      results.push(rel);
    }
  }
  return results.sort();
}

// Discover sections and items dynamically from configured directories
const resolvedSections = [];
for (const sec of config.sections) {
  const absDir = path.join(repoRoot, sec.dir);
  const orderList = sec.order || [];
  const slugOverrides = sec.slugOverrides || {};
  const titleOverrides = sec.titleOverrides || {};

  let files = await listMarkdownFiles(absDir, '', Boolean(sec.recursive));

  if (Array.isArray(sec.include)) {
    const missing = sec.include.filter((file) => !files.includes(file));
    if (missing.length > 0) {
      throw new Error(`Section "${sec.title}" includes missing files: ${missing.join(', ')}`);
    }
    files = [...sec.include];
  }

  const order = orderList.length > 0 ? orderList : Array.isArray(sec.include) ? sec.include : [];

  files.sort((a, b) => {
    const ia = order.indexOf(a);
    const ib = order.indexOf(b);
    if (ia !== -1 && ib !== -1) return ia - ib;
    if (ia !== -1) return -1;
    if (ib !== -1) return 1;
    return a.localeCompare(b);
  });

  const items = [];
  for (const rel of files) {
    const source = path.posix.join(sec.dir.replace(/\\/g, '/'), rel);
    const rawMd = await fs.readFile(path.join(repoRoot, source), 'utf8');
    const extracted = extractTitleAndSummary(rawMd, path.posix.basename(rel));
    const slug =
      rel === sec.indexFile
        ? 'index'
        : slugOverrides[rel] || slugify(rel.replace(/\.md$/i, '').replace(/\//g, '-'));

    items.push({
      slug,
      title: titleOverrides[rel] || extracted.title,
      summary: extracted.summary,
      source,
      section: sec.title,
      rawMd,
    });
  }
  resolvedSections.push({ title: sec.title, items });
}

const allItems = resolvedSections.flatMap((s) => s.items);
const sourceToOut = new Map();
for (const item of allItems) {
  sourceToOut.set(item.source, item.slug);
}

// GitHub Pages serves `docs/deployment` for `docs/deployment.html`, so all
// internal documentation links stay extensionless.
function pageHref(slug) {
  return slug === 'index' ? './' : `./${slug}`;
}

// `llms.txt` is a standalone entry point for agents, so its links are absolute.
// `siteOrigin` is optional: without it the build keeps the relative fallback.
function publicDocHref(slug) {
  const rel = slug === 'index' ? 'docs/' : `docs/${slug}`;
  const origin = typeof config.siteOrigin === 'string' ? config.siteOrigin.replace(/\/+$/, '') : '';
  return origin ? `${origin}/${rel}` : `./${rel}`;
}

// Validate every guide link before writing output. A guide may link to another
// guide, to a repository file, or to a repository document anchor. Missing
// targets and anchors fail the build instead of producing a silent dead link.
const anchorCache = new Map();
async function anchorsFor(relPath, slugFn = slugify) {
  const key = `${slugFn === githubSlugify ? 'github' : 'site'}:${relPath}`;
  if (!anchorCache.has(key)) {
    const raw = await fs.readFile(path.join(repoRoot, relPath), 'utf8');
    anchorCache.set(key, headingIds(raw, slugFn));
  }
  return anchorCache.get(key);
}

async function validateGuideLinks() {
  const errors = [];
  for (const item of allItems) {
    const ownAnchors = await anchorsFor(item.source);
    for (const href of markdownLinks(item.rawMd)) {
      if (/^(https?:|mailto:)/.test(href)) continue;
      const [rawPath, hash] = href.split('#');
      const anchor = hash ? decodeURIComponent(hash) : '';
      if (!rawPath) {
        if (anchor && !ownAnchors.has(anchor)) {
          errors.push(`${item.source}: missing anchor #${anchor}`);
        }
        continue;
      }
      const resolved = path.posix.normalize(
        path.posix.join(path.posix.dirname(item.source), rawPath)
      );
      let stat;
      try {
        stat = await fs.stat(path.join(repoRoot, resolved));
      } catch {
        errors.push(`${item.source}: missing link target ${rawPath}`);
        continue;
      }
      if (anchor && stat.isFile() && resolved.endsWith('.md')) {
        const targetAnchors = sourceToOut.has(resolved)
          ? await anchorsFor(resolved)
          : await anchorsFor(resolved, githubSlugify);
        if (!targetAnchors.has(anchor)) {
          errors.push(`${item.source}: missing anchor #${anchor} in ${resolved}`);
        }
      }
    }
  }
  if (errors.length > 0) {
    throw new Error(`Guide link validation failed:\n${errors.join('\n')}`);
  }
}
await validateGuideLinks();

function resolveLink(href, sourcePath) {
  if (!href || href.startsWith('http://') || href.startsWith('https://') || href.startsWith('#') || href.startsWith('mailto:')) {
    return { href, external: href.startsWith('http') };
  }
  const [rawPath, hash] = href.split('#');
  const sourceDir = path.posix.dirname(sourcePath);
  const resolved = path.posix.normalize(path.posix.join(sourceDir, rawPath));
  const suffix = hash ? `#${hash}` : '';

  if (sourceToOut.has(resolved)) {
    return { href: `${pageHref(sourceToOut.get(resolved))}${suffix}`, external: false };
  }
  return {
    href: `${config.githubRepo}/${resolved}${suffix}`,
    external: true,
  };
}

function renderInline(text, sourcePath) {
  const tokens = [];
  let work = text.replace(/`([^`]+)`/g, (_, code) => {
    const idx = tokens.length;
    tokens.push(`<code>${escapeHtml(code)}</code>`);
    return `\u0000T${idx}\u0000`;
  });

  work = escapeHtml(work);

  work = work.replace(/\[([^\]]+)\]\(([^)\s]+)(?:\s+&quot;(.*?)&quot;)?\)/g, (_, label, url, title) => {
    const { href, external } = resolveLink(unescapeHtml(url.trim()), sourcePath);
    const titleAttr = title ? ` title="${title}"` : '';
    const attrs = external ? ' target="_blank" rel="noopener noreferrer"' : '';
    return `<a href="${escapeHtml(href)}"${titleAttr}${attrs}>${label}</a>`;
  });

  work = work.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  work = work.replace(/(^|[\s(])\*([^*]+)\*(?=[\s).,;:]|$)/g, '$1<em>$2</em>');
  work = work.replace(/\u0000T(\d+)\u0000/g, (_, idx) => tokens[Number(idx)]);
  return work;
}

function parseTableRow(line) {
  return line
    .trim()
    .replace(/^\|/, '')
    .replace(/\|$/, '')
    .split(/(?<!\\)\|/)
    .map((cell) => cell.replace(/\\\|/g, '|').trim());
}

function isTableSeparator(line) {
  return /^\|?(\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?$/.test(line.trim());
}

const listMarker = /^( *)([-*+]|\d+\.)( +)(.*)$/;

function renderList(lines, start, renderBlocks) {
  const [, indent, firstMarker] = lines[start].match(listMarker);
  const ordered = firstMarker.endsWith('.');
  const tag = ordered ? 'ol' : 'ul';
  const items = [];
  let i = start;
  while (i < lines.length) {
    const marker = lines[i].match(listMarker);
    if (!marker || marker[1] !== indent || marker[2].endsWith('.') !== ordered) break;
    const contentIndent = indent.length + marker[2].length + marker[3].length;
    const padding = ' '.repeat(contentIndent);
    const content = [marker[4]];
    i++;
    while (i < lines.length) {
      if (!lines[i].trim()) {
        content.push('');
      } else if (lines[i].startsWith(padding)) {
        content.push(lines[i].slice(contentIndent));
      } else {
        break;
      }
      i++;
    }
    items.push(`<li>${renderBlocks(content)}</li>`);
  }
  const startNumber = Number.parseInt(firstMarker, 10);
  const offset = ordered && startNumber !== 1 ? ` start="${startNumber}"` : '';
  return { html: `<${tag}${offset}>${items.join('')}</${tag}>`, next: i };
}

function renderMarkdown(rawMd, sourcePath) {
  const lines = stripFrontmatter(rawMd).replace(/\r\n/g, '\n').split('\n');
  const toc = [];
  const bodyHtml = renderBlocks(lines, sourcePath, toc, new Map());
  return { bodyHtml, toc };
}

function renderBlocks(lines, sourcePath, toc, usedIds) {
  function uniqueId(base) {
    const count = usedIds.get(base) || 0;
    usedIds.set(base, count + 1);
    return count === 0 ? base : `${base}-${count}`;
  }

  const html = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];

    if (!line.trim()) {
      i += 1;
      continue;
    }

    const fenceMatch = line.match(/^```([\w-]*)\s*$/);
    if (fenceMatch) {
      const lang = fenceMatch[1] || 'text';
      const codeLines = [];
      i += 1;
      while (i < lines.length && !lines[i].startsWith('```')) {
        codeLines.push(lines[i]);
        i += 1;
      }
      i += 1;
      html.push(
        `<div class="code-block"><div class="code-block-bar"><span>${escapeHtml(lang)}</span><button type="button" class="code-copy-btn">Copy</button></div><pre><code>${escapeHtml(codeLines.join('\n'))}</code></pre></div>`
      );
      continue;
    }

    if (/^(-{3,}|\*{3,}|_{3,})$/.test(line.trim())) {
      html.push('<hr>');
      i += 1;
      continue;
    }

    const headingMatch = line.match(/^(#{1,4})\s+(.+)$/);
    if (headingMatch) {
      const level = headingMatch[1].length;
      const rawText = headingMatch[2].trim();
      const id = uniqueId(slugify(rawText));
      const rendered = renderInline(rawText, sourcePath);
      if (level === 2 || level === 3) {
        toc.push({
          level,
          id,
          text: rawText.replace(/`([^`]+)`/g, '$1').replace(/\[([^\]]+)\]\([^)]+\)/g, '$1'),
        });
      }
      html.push(`<h${level} id="${id}">${rendered}</h${level}>`);
      i += 1;
      continue;
    }

    if (line.trimStart().startsWith('>')) {
      const qLines = [];
      while (i < lines.length && lines[i].trimStart().startsWith('>')) {
        qLines.push(lines[i].replace(/^\s*>\s?/, ''));
        i += 1;
      }
      html.push(`<blockquote><p>${renderInline(qLines.join(' '), sourcePath)}</p></blockquote>`);
      continue;
    }

    if (line.includes('|') && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
      const headers = parseTableRow(line);
      i += 2;
      const rows = [];
      while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
        rows.push(parseTableRow(lines[i]));
        i += 1;
      }
      const thead = `<thead><tr>${headers.map((h) => `<th>${renderInline(h, sourcePath)}</th>`).join('')}</tr></thead>`;
      const tbody = `<tbody>${rows
        .map((r) => `<tr>${r.map((c) => `<td>${renderInline(c, sourcePath)}</td>`).join('')}</tr>`)
        .join('')}</tbody>`;
      html.push(`<div class="table-wrap"><table>${thead}${tbody}</table></div>`);
      continue;
    }

    if (listMarker.test(line)) {
      const list = renderList(lines, i, content => renderBlocks(content, sourcePath, toc, usedIds));
      html.push(list.html);
      i = list.next;
      continue;
    }

    const pLines = [];
    while (
      i < lines.length &&
      lines[i].trim() &&
      !/^```([\w-]*)\s*$/.test(lines[i]) &&
      !/^#{1,4}\s+/.test(lines[i]) &&
      !lines[i].trimStart().startsWith('>') &&
      !listMarker.test(lines[i]) &&
      !(lines[i].includes('|') && i + 1 < lines.length && isTableSeparator(lines[i + 1]))
    ) {
      pLines.push(lines[i].trim());
      i += 1;
    }
    html.push(`<p>${renderInline(pLines.join(' '), sourcePath)}</p>`);
  }
  return html.join('\n');
}

function buildSidebar(currentSlug) {
  return resolvedSections
    .map((sec) => {
      const links = sec.items
        .map((item) => {
          const active = item.slug === currentSlug ? ' is-active' : '';
          const aria = item.slug === currentSlug ? ' aria-current="page"' : '';
          return `<a class="side-link${active}" href="${pageHref(item.slug)}"${aria}>${escapeHtml(item.title)}</a>`;
        })
        .join('\n');
      return `<div class="side-group"><div class="side-title">${escapeHtml(sec.title)}</div>${links}</div>`;
    })
    .join('\n');
}

function buildPageHtml(item, idx, bodyHtml, toc) {
  const prev = idx > 0 ? allItems[idx - 1] : null;
  const next = idx < allItems.length - 1 ? allItems[idx + 1] : null;
  const sidebarHtml = buildSidebar(item.slug);

  const tocHtml =
    toc.length > 0
      ? toc
          .map(
            (h) =>
              `<a class="toc-link toc-l${h.level}" href="#${escapeHtml(h.id)}">${escapeHtml(h.text)}</a>`
          )
          .join('\n')
      : '<span class="toc-empty">Single-section guide</span>';

  const pagerHtml = `<nav class="doc-pager" aria-label="Pagination">
    ${prev ? `<a class="pager-card" href="${pageHref(prev.slug)}"><span class="pager-dir">Previous</span><span class="pager-title">${escapeHtml(prev.title)}</span></a>` : '<span></span>'}
    ${next ? `<a class="pager-card pager-next" href="${pageHref(next.slug)}"><span class="pager-dir">Next</span><span class="pager-title">${escapeHtml(next.title)}</span></a>` : '<span></span>'}
  </nav>`;

  const rawJson = JSON.stringify(item.rawMd).replace(/</g, '\\u003c');

  return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>${escapeHtml(item.title)} — Myrlet Docs</title>
  <meta name="description" content="${escapeHtml(item.summary)}">
  <meta name="color-scheme" content="light dark">
  <meta name="theme-color" content="#f6f7f9" media="(prefers-color-scheme: light)">
  <meta name="theme-color" content="#0b0d11" media="(prefers-color-scheme: dark)">
  <link rel="icon" type="image/svg+xml" sizes="any" href="../assets/favicon-light.svg" media="(prefers-color-scheme: light)">
  <link rel="icon" type="image/svg+xml" sizes="any" href="../assets/favicon-dark.svg" media="(prefers-color-scheme: dark)">
${themeInitScript}
  <link rel="preconnect" href="https://fonts.googleapis.com">
  <link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
  <link href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&family=JetBrains+Mono:wght@400;500&display=swap" rel="stylesheet">
  <link rel="stylesheet" href="../styles.css">
  <link rel="stylesheet" href="../docs.css">
</head>
<body class="docs-page">
${markSprite}
  <header class="topbar" id="top">
    <div class="docs-topbar-inner">
      <div class="topbar-left">
        <a class="brand" href="../" aria-label="Myrlet home">
          ${brandMark(22)}
          <span class="brand-name">Myrlet</span>
        </a>
        <span class="topbar-sep">/</span>
        <a class="topbar-docs-label" href="./">Docs</a>
      </div>
      <div class="topbar-actions">
        <button type="button" class="search-open" id="search-open" aria-label="Search documentation" aria-haspopup="dialog" aria-controls="search-dialog">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/></svg>
          <span class="search-open-label">Search</span>
          <kbd class="search-kbd">Ctrl K</kbd>
        </button>
${themeSegmentHtml}
        <a class="btn btn-ghost btn-sm topbar-llms-link" href="../llms.txt">llms.txt</a>
        <a class="btn btn-ghost btn-sm topbar-home-link" href="../">Home</a>
        <a class="btn btn-primary btn-sm" href="https://github.com/myrlet/myrlet">GitHub</a>
      </div>
    </div>
  </header>

  <dialog class="search-dialog" id="search-dialog" aria-label="Search documentation">
    <div class="search-form">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/></svg>
      <input class="search-input" id="search-input" type="search" placeholder="Search the guides…" autocomplete="off" role="combobox" aria-expanded="false" aria-controls="search-results" aria-autocomplete="list">
      <kbd class="search-kbd">Esc</kbd>
    </div>
    <div class="search-results" id="search-results" role="listbox" aria-label="Search results"></div>
    <p class="search-hint">Use ↑ ↓ to move, Enter to open, Esc to close.</p>
  </dialog>

  <div class="docs-layout">
    <aside class="docs-sidebar" aria-label="Documentation navigation">
      ${sidebarHtml}
    </aside>

    <main class="docs-main">
      <div class="doc-meta-bar">
        <span class="doc-crumb">${escapeHtml(item.section)} · <code>${escapeHtml(item.source)}</code></span>
        <div class="doc-meta-actions">
          <button type="button" class="btn btn-secondary btn-sm" id="copy-md-btn">Copy Markdown</button>
          <a class="btn btn-ghost btn-sm" href="${escapeHtml(`${config.githubRepo}/${item.source}`)}" target="_blank" rel="noopener noreferrer">Source ↗</a>
        </div>
      </div>

      <article class="doc-prose">
        ${bodyHtml}
      </article>

      ${pagerHtml}
    </main>

    <aside class="docs-toc" aria-label="On this page">
      <div class="toc-heading">On this page</div>
      <nav class="toc-nav">
        ${tocHtml}
      </nav>
    </aside>
  </div>

${themeControllerScript}
  <script>
    (() => {
      const rawMarkdown = ${rawJson};
      const copyMdBtn = document.getElementById('copy-md-btn');
      if (copyMdBtn) {
        copyMdBtn.addEventListener('click', async () => {
          try {
            await navigator.clipboard.writeText(rawMarkdown);
            copyMdBtn.textContent = 'Copied';
            setTimeout(() => { copyMdBtn.textContent = 'Copy Markdown'; }, 1800);
          } catch {
            copyMdBtn.textContent = 'Copy failed';
          }
        });
      }
      document.querySelectorAll('.code-copy-btn').forEach((btn) => {
        btn.addEventListener('click', async () => {
          const code = btn.closest('.code-block')?.querySelector('code')?.textContent || '';
          try {
            await navigator.clipboard.writeText(code);
            btn.textContent = 'Copied';
            setTimeout(() => { btn.textContent = 'Copy'; }, 1500);
          } catch {}
        });
      });
    })();
  </script>
  <script src="../search.js" defer></script>
</body>
</html>`;
}

// Clean and rebuild output directory so removed docs disappear automatically
await fs.rm(outDir, { recursive: true, force: true });
await fs.mkdir(outDir, { recursive: true });

const llmsLines = [
  '# Myrlet',
  '',
  '> Self-hosted Rust task broker for Claude Code, Codex, and Pi.',
  '',
  '## Published Guides',
  '',
];

const searchPages = [];

for (let idx = 0; idx < allItems.length; idx += 1) {
  const item = allItems[idx];
  const { bodyHtml, toc } = renderMarkdown(item.rawMd, item.source);
  const html = buildPageHtml(item, idx, bodyHtml, toc);
  await fs.writeFile(path.join(outDir, `${item.slug}.html`), html, 'utf8');
  llmsLines.push(`- [${item.title}](${publicDocHref(item.slug)}): ${item.summary} (source: ${config.githubRepo}/${item.source})`);
  searchPages.push({
    slug: item.slug,
    title: item.title,
    section: item.section,
    summary: item.summary,
    headings: toc.map((heading) => ({ id: heading.id, text: heading.text })),
    text: plainTextMarkdown(item.rawMd).slice(0, 30000),
  });
}

await fs.writeFile(
  path.join(outDir, 'search-index.json'),
  `${JSON.stringify({ pages: searchPages })}\n`,
  'utf8'
);

llmsLines.push('');

await fs.writeFile(path.join(__dirname, 'llms.txt'), llmsLines.join('\n'), 'utf8');
console.log(`Built ${allItems.length} guide pages into site/docs/ and generated site/llms.txt`);
