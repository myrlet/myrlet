import fs from 'node:fs/promises';
import path from 'node:path';
import { localeInfo } from './config.mjs';
import { extractTitleAndSummary, slugify } from './source.mjs';

async function listMarkdownFiles(absDir, relPrefix = '', recursive = false, exclude = []) {
  const entries = await fs.readdir(absDir, { withFileTypes: true });
  const results = [];
  for (const entry of entries) {
    const rel = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
    const full = path.join(absDir, entry.name);
    if (entry.isDirectory() && recursive) {
      if (relPrefix === '' && exclude.includes(entry.name)) continue;
      results.push(...(await listMarkdownFiles(full, rel, true, [])));
    } else if (entry.isFile() && entry.name.endsWith('.md')) {
      results.push(rel);
    }
  }
  return results.sort();
}

async function readItems(repoRoot, sec, locale) {
  const absDir = path.join(repoRoot, sec.dir);
  const orderList = sec.order || [];
  const slugOverrides = sec.slugOverrides || {};
  const titleOverrides = sec.titleOverrides || {};

  let files = await listMarkdownFiles(
    absDir,
    '',
    Boolean(sec.recursive),
    sec.exclude || []
  );

  if (Array.isArray(sec.include)) {
    const missing = sec.include.filter((file) => !files.includes(file));
    if (missing.length > 0) {
      throw new Error(`Section "${sec.title}" includes missing files: ${missing.join(', ')}`);
    }
    files = [...sec.include];
  }

  const order = orderList.length > 0 ? orderList : Array.isArray(sec.include) ? sec.include : [];
  if (new Set(order).size !== order.length) {
    throw new Error(`Section "${sec.title}" repeats a navigation file`);
  }
  const unpairedFiles = Array.isArray(sec.unpaired) ? sec.unpaired : [];
  const missingUnpaired = unpairedFiles.filter((file) => !files.includes(file));
  if (missingUnpaired.length > 0) {
    throw new Error(
      `Section "${sec.title}" marks missing unpaired files: ${missingUnpaired.join(', ')}`
    );
  }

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
      file: rel,
      slug,
      title: titleOverrides[rel] || extracted.title,
      summary: extracted.summary,
      source,
      section: sec.title,
      rawMd,
      locale,
      unpaired: unpairedFiles.includes(rel),
    });
  }
  return items;
}

// Optional navigation groups. `order` still drives the flat pager and search
// order; `groups` only reorganizes the sidebar into audiences.
function navigationGroups(sec, items) {
  let groups;
  if (Array.isArray(sec.groups) && sec.groups.length > 0) {
    const assigned = new Set();
    groups = sec.groups.map((group) => {
      if (typeof group.title !== 'string' || !group.title.trim() || !Array.isArray(group.files)) {
        throw new Error(`Section "${sec.title}" has an invalid navigation group`);
      }
      const groupItems = group.files.map((file) => {
        const item = items.find((entry) => entry.file === file);
        if (!item) {
          throw new Error(
            `Section "${sec.title}" group "${group.title}" names a missing file: ${file}`
          );
        }
        if (assigned.has(file)) {
          throw new Error(
            `Section "${sec.title}" lists ${file} in more than one navigation group`
          );
        }
        assigned.add(file);
        return item;
      });
      return {
        title: group.title,
        items: groupItems,
        links: Array.isArray(group.links) ? group.links : [],
      };
    });
    const ungrouped = items.filter((item) => !assigned.has(item.file));
    if (ungrouped.length > 0) {
      throw new Error(
        `Section "${sec.title}" navigation groups omit: ${ungrouped.map((item) => item.file).join(', ')}`
      );
    }
  } else {
    groups = [{ title: sec.title, items, links: [] }];
  }
  for (const group of groups) {
    for (const item of group.items) item.section = group.title;
  }
  return groups;
}

// The website has exactly one publishable source. Reject any configuration that
// tries to publish internal documentation.
const PUBLISH_ROOT = 'docs/guides';
function validateSections(sections) {
  for (const section of sections) {
    const dir = path.posix.normalize(section.dir.replace(/\\/g, '/'));
    if (dir !== PUBLISH_ROOT && !dir.startsWith(`${PUBLISH_ROOT}/`)) {
      throw new Error(
        `Publication allowlist violation: section "${section.title}" points at "${section.dir}", but only ${PUBLISH_ROOT}/ may be published.`
      );
    }
  }
}

// Discover sections and items dynamically from configured directories. Each
// section belongs to exactly one locale; the English section excludes `zh` so
// the recursive scan cannot publish Chinese pages as English ones.
export async function discoverGuides(repoRoot, config) {
  validateSections(config.sections);
  const sections = [];
  const localeInfos = new Map();
  const localeItems = new Map();
  for (const sec of config.sections) {
    const name = sec.locale || 'en';
    if (!localeInfos.has(name)) {
      localeInfos.set(name, localeInfo(name, config.locales));
      localeItems.set(name, []);
    }
    const locale = localeInfos.get(name);
    const items = await readItems(repoRoot, sec, locale);
    const groups = navigationGroups(sec, items);
    sections.push({ locale, items, groups });
    localeItems.get(name).push(...items);
  }

  const allItems = sections.flatMap((s) => s.items);
  const sourceToItem = new Map();
  // Validate actual destinations before locale Sets collapse duplicates or the output is cleared.
  const destinations = new Map();
  for (const item of allItems) {
    if (sourceToItem.has(item.source)) throw new Error(`Duplicate guide source: ${item.source}`);
    const target = path.posix.join(item.locale.output, `${item.slug}.html`);
    if (destinations.has(target)) {
      throw new Error(`Duplicate guide output ${target}: ${destinations.get(target)} and ${item.source}`);
    }
    sourceToItem.set(item.source, item);
    destinations.set(target, item.source);
  }

  return { sections, allItems, localeInfos, localeItems, sourceToItem };
}
