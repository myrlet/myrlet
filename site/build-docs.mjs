#!/usr/bin/env node
/**
 * Zero-dependency directory-driven static docs builder for Myrlet.
 * Discovers Markdown files from directories configured in site/docs-config.json
 * and compiles them into site/docs/*.html plus site/llms.txt.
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
            <span class="theme-segment-label">System</span>
          </button>
          <button type="button" class="theme-segment-btn" data-theme-choice="light" aria-label="Use the light color theme" title="Light" aria-pressed="false">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"/></svg>
            <span class="theme-segment-label">Light</span>
          </button>
          <button type="button" class="theme-segment-btn" data-theme-choice="dark" aria-label="Use the dark color theme" title="Dark" aria-pressed="false">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>
            <span class="theme-segment-label">Dark</span>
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

function escapeHtml(str) {
  return str
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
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

  files.sort((a, b) => {
    const ia = orderList.indexOf(a);
    const ib = orderList.indexOf(b);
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
  sourceToOut.set(item.source, `${item.slug}.html`);
}

function resolveLink(href, sourcePath) {
  if (!href || href.startsWith('http://') || href.startsWith('https://') || href.startsWith('#') || href.startsWith('mailto:')) {
    return { href, external: href.startsWith('http') };
  }
  const [rawPath, hash] = href.split('#');
  const sourceDir = path.posix.dirname(sourcePath);
  const resolved = path.posix.normalize(path.posix.join(sourceDir, rawPath));
  const suffix = hash ? `#${hash}` : '';

  if (sourceToOut.has(resolved)) {
    return { href: `./${sourceToOut.get(resolved)}${suffix}`, external: false };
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

  work = work.replace(/\[([^\]]+)\]\(([^)]+)\)/g, (_, label, url) => {
    const { href, external } = resolveLink(url.trim(), sourcePath);
    const attrs = external ? ' target="_blank" rel="noopener noreferrer"' : '';
    return `<a href="${escapeHtml(href)}"${attrs}>${label}</a>`;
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
  const sectionBlocks = resolvedSections
    .map((sec) => {
      const links = sec.items
        .map((item) => {
          const active = item.slug === currentSlug ? ' is-active' : '';
          const aria = item.slug === currentSlug ? ' aria-current="page"' : '';
          return `<a class="side-link${active}" href="./${item.slug}.html"${aria}>${escapeHtml(item.title)}</a>`;
        })
        .join('\n');
      return `<div class="side-group"><div class="side-title">${escapeHtml(sec.title)}</div>${links}</div>`;
    })
    .join('\n');

  const extLinks = (config.externalLinks || [])
    .map(
      (link) =>
        `<a class="side-link side-external" href="${escapeHtml(link.href)}" target="_blank" rel="noopener noreferrer">${escapeHtml(link.title)} ↗</a>`
    )
    .join('\n');

  return `${sectionBlocks}
<div class="side-group"><div class="side-title">Reference on GitHub</div>${extLinks}</div>`;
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
    ${prev ? `<a class="pager-card" href="./${prev.slug}.html"><span class="pager-dir">Previous</span><span class="pager-title">${escapeHtml(prev.title)}</span></a>` : '<span></span>'}
    ${next ? `<a class="pager-card pager-next" href="./${next.slug}.html"><span class="pager-dir">Next</span><span class="pager-title">${escapeHtml(next.title)}</span></a>` : '<span></span>'}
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
  <header class="topbar" id="top">
    <div class="docs-topbar-inner">
      <div class="topbar-left">
        <a class="brand" href="../index.html" aria-label="Myrlet home">
          <span class="brand-mark brand-mark-22" aria-hidden="true"></span>
          <span class="brand-name">Myrlet</span>
        </a>
        <span class="topbar-sep">/</span>
        <a class="topbar-docs-label" href="./index.html">Docs</a>
      </div>
      <div class="topbar-actions">
${themeSegmentHtml}
        <a class="btn btn-ghost btn-sm topbar-llms-link" href="../llms.txt">llms.txt</a>
        <a class="btn btn-ghost btn-sm topbar-home-link" href="../index.html">Home</a>
        <a class="btn btn-primary btn-sm" href="https://github.com/myrlet/myrlet">GitHub</a>
      </div>
    </div>
  </header>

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

for (let idx = 0; idx < allItems.length; idx += 1) {
  const item = allItems[idx];
  const { bodyHtml, toc } = renderMarkdown(item.rawMd, item.source);
  const html = buildPageHtml(item, idx, bodyHtml, toc);
  await fs.writeFile(path.join(outDir, `${item.slug}.html`), html, 'utf8');
  llmsLines.push(`- [${item.title}](./docs/${item.slug}.html): ${item.summary} (source: ${config.githubRepo}/${item.source})`);
}

llmsLines.push('', '## Architecture Contract (GitHub)', '');
for (const ext of config.externalLinks || []) {
  llmsLines.push(`- [${ext.title}](${ext.href})`);
}
llmsLines.push('');

await fs.writeFile(path.join(__dirname, 'llms.txt'), llmsLines.join('\n'), 'utf8');
console.log(`Built ${allItems.length} guide pages into site/docs/ and generated site/llms.txt`);
