// Unicode-aware heading slugger. It keeps the historical ASCII output identical
// while preserving CJK letters, so Chinese headings get stable, linkable ids.
export function slugify(text) {
  return text
    .toLowerCase()
    .replace(/<[^>]+>/g, '')
    .replace(/[`*_~]/g, '')
    .replace(/[^\p{L}\p{N}\s-]/gu, '')
    .trim()
    .replace(/\s+/g, '-');
}

export function stripFrontmatter(md) {
  if (!md.startsWith('---\n')) return md;
  const end = md.indexOf('\n---\n', 4);
  if (end === -1) return md;
  return md.slice(end + 5).trimStart();
}

// Rendering and anchor validation must allocate duplicate ids in the same order.
export function claimHeadingId(ids, base) {
  let candidate = base;
  let count = 0;
  while (ids.has(candidate)) candidate = `${base}-${++count}`;
  ids.add(candidate);
  return candidate;
}

export function extractTitleAndSummary(rawMd, fallbackName) {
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
