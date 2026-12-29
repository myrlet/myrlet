import { escapeHtml } from './html.mjs';
import { claimHeadingId, slugify, stripFrontmatter } from './source.mjs';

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

function renderInline(text, resolveLink) {
  const tokens = [];
  let work = text.replace(/`([^`]+)`/g, (_, code) => {
    const idx = tokens.length;
    tokens.push(`<code>${escapeHtml(code)}</code>`);
    return `\u0000T${idx}\u0000`;
  });

  work = escapeHtml(work);

  work = work.replace(/\[([^\]]+)\]\(([^)\s]+)(?:\s+&quot;(.*?)&quot;)?\)/g, (_, label, url, title) => {
    const { href, external } = resolveLink(unescapeHtml(url.trim()));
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

export function renderMarkdown({ rawMd, locale }, resolveLink) {
  const lines = stripFrontmatter(rawMd).replace(/\r\n/g, '\n').split('\n');
  const toc = [];
  const bodyHtml = renderBlocks(lines, {
    toc,
    usedIds: new Set(),
    copyLabel: escapeHtml(locale.chrome.copy),
    inline: text => renderInline(text, resolveLink),
  });
  return { bodyHtml, toc };
}

function renderBlocks(lines, state) {
  const { inline, copyLabel, toc, usedIds } = state;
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
        `<div class="code-block"><div class="code-block-bar"><span>${escapeHtml(lang)}</span><button type="button" class="code-copy-btn" aria-live="polite">${copyLabel}</button></div><pre><code>${escapeHtml(codeLines.join('\n'))}</code></pre></div>`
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
      const id = claimHeadingId(usedIds, slugify(rawText));
      const rendered = inline(rawText);
      const inOutline = level === 2 || level === 3;
      if (inOutline) {
        toc.push({
          level,
          id,
          text: rawText.replace(/`([^`]+)`/g, '$1').replace(/\[([^\]]+)\]\([^)]+\)/g, '$1'),
        });
      }
      // Native fragment navigation moves focus out of the collapsed outline.
      html.push(`<h${level} id="${id}"${inOutline ? ' tabindex="-1"' : ''}>${rendered}</h${level}>`);
      i += 1;
      continue;
    }

    if (line.trimStart().startsWith('>')) {
      const qLines = [];
      while (i < lines.length && lines[i].trimStart().startsWith('>')) {
        qLines.push(lines[i].replace(/^\s*>\s?/, ''));
        i += 1;
      }
      html.push(`<blockquote><p>${inline(qLines.join(' '))}</p></blockquote>`);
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
      const thead = `<thead><tr>${headers.map((h) => `<th>${inline(h)}</th>`).join('')}</tr></thead>`;
      const tbody = `<tbody>${rows
        .map((r) => `<tr>${r.map((c) => `<td>${inline(c)}</td>`).join('')}</tr>`)
        .join('')}</tbody>`;
      html.push(`<div class="table-wrap"><table>${thead}${tbody}</table></div>`);
      continue;
    }

    if (listMarker.test(line)) {
      const list = renderList(lines, i, content => renderBlocks(content, state));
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
    html.push(`<p>${inline(pLines.join(' '))}</p>`);
  }
  return html.join('\n');
}
