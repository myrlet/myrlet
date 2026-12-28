import fs from 'node:fs/promises';
import path from 'node:path';
import { claimHeadingId, slugify, stripFrontmatter } from './source.mjs';

// Map an item to the path served under site/: `docs/`, `docs/zh/`, or a page.
function itemPagePath(item) {
  const dir = item.locale.output ? `${item.locale.output}/` : '';
  return item.slug === 'index' ? `docs/${dir}` : `docs/${dir}${item.slug}`;
}

function pageDir(item) {
  return item.locale.output ? `docs/${item.locale.output}/` : 'docs/';
}

// Relative clean URL from one page to another, including a locale switch or a
// cross-locale cross-guide link.
export function relativeUrl(fromItem, toItem) {
  let rel = path.posix.relative(pageDir(fromItem), itemPagePath(toItem));
  if (rel === '') return './';
  if (!rel.startsWith('.')) rel = `./${rel}`;
  if (toItem.slug === 'index' && !rel.endsWith('/')) rel += '/';
  return rel;
}

// `llms.txt` is a standalone entry point for agents, so its links are absolute.
// `siteOrigin` is optional: without it the build keeps the relative fallback.
export function publicDocHref(item, origin) {
  const rel = itemPagePath(item);
  return origin ? `${origin}/${rel}` : `./${rel}`;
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
    claimHeadingId(ids, slugFn(match[2].trim()));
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

function linkTarget(item, rawPath) {
  return path.posix.join(path.posix.dirname(item.source), rawPath);
}

// Validate every guide link before writing output. A guide may link to another
// guide, to a repository file, or to a repository document anchor. Missing
// targets and anchors fail the build instead of producing a silent dead link.
export async function validateGuideLinks(repoRoot, { allItems }) {
  // Published guides are already loaded. Only repository Markdown needs a second lookup.
  const anchors = new Map(allItems.map(item => [item.source, headingIds(item.rawMd)]));
  async function anchorsFor(relPath) {
    if (!anchors.has(relPath)) {
      const raw = await fs.readFile(path.join(repoRoot, relPath), 'utf8');
      anchors.set(relPath, headingIds(raw, githubSlugify));
    }
    return anchors.get(relPath);
  }

  const errors = [];
  for (const item of allItems) {
    const ownAnchors = anchors.get(item.source);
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
      const resolved = linkTarget(item, rawPath);
      let stat;
      try {
        stat = await fs.stat(path.join(repoRoot, resolved));
      } catch {
        errors.push(`${item.source}: missing link target ${rawPath}`);
        continue;
      }
      if (anchor && stat.isFile() && resolved.endsWith('.md')) {
        const targetAnchors = await anchorsFor(resolved);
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

export function resolveLink(href, item, sourceToItem, githubRepo) {
  if (!href || href.startsWith('http://') || href.startsWith('https://') || href.startsWith('#') || href.startsWith('mailto:')) {
    return { href, external: href.startsWith('http') };
  }
  const [rawPath, hash] = href.split('#');
  const resolved = linkTarget(item, rawPath);
  const suffix = hash ? `#${hash}` : '';

  const target = sourceToItem.get(resolved);
  if (target) {
    return { href: `${relativeUrl(item, target)}${suffix}`, external: false };
  }
  return {
    href: `${githubRepo}/${resolved}${suffix}`,
    external: true,
  };
}
