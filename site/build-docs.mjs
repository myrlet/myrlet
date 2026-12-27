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
 * Locale configuration is explicit. Each section names one locale, and the
 * recursive English section excludes the `zh` directory so the two languages
 * never blend into a single sidebar or search index.
 */
const localeConfigs = config.locales || {};

const CHROME = {
  en: {
    langSwitchLabel: 'Language',
    searchAria: 'Search documentation',
    searchPlaceholder: 'Search the guides…',
    searchHint: 'Use ↑ ↓ to move, Enter to open, Esc to close.',
    searchResults: 'Search results',
    navAria: 'Documentation navigation',
    guides: 'All guides',
    onThisPage: 'On this page',
    singleSection: 'Single-section guide',
    pagerAria: 'Pagination',
    previous: 'Previous',
    next: 'Next',
    copyMarkdown: 'Copy Markdown',
    copied: 'Copied',
    copyFailed: 'Copy failed',
    copy: 'Copy',
    source: 'Source',
    skip: 'Skip to content',
    close: 'Close search',
    brandHome: 'Myrlet home',
    colorTheme: 'Color theme',
    themeSystem: 'Follow the system color theme',
    themeLight: 'Use the light color theme',
    themeDark: 'Use the dark color theme',
    themeSystemTitle: 'System',
    themeLightTitle: 'Light',
    themeDarkTitle: 'Dark',
    searchLoading: 'Loading index…',
    searchUnavailable: 'Search is unavailable. Reopen search to retry.',
    searchEmpty: 'Type to search the guides and their commands.',
    searchNoMatches: 'No matches for “{query}”.',
  },
  zh: {
    langSwitchLabel: '语言',
    searchAria: '搜索文档',
    searchPlaceholder: '搜索指南…',
    searchHint: '使用 ↑ ↓ 移动，Enter 打开，Esc 关闭。',
    searchResults: '搜索结果',
    navAria: '文档导航',
    guides: '全部指南',
    onThisPage: '本页内容',
    singleSection: '单节指南',
    pagerAria: '分页',
    previous: '上一篇',
    next: '下一篇',
    copyMarkdown: '复制 Markdown',
    copied: '已复制',
    copyFailed: '复制失败',
    copy: '复制',
    source: '源码',
    skip: '跳至正文',
    close: '关闭搜索',
    brandHome: 'Myrlet 首页',
    colorTheme: '配色主题',
    themeSystem: '跟随系统配色主题',
    themeLight: '使用浅色主题',
    themeDark: '使用深色主题',
    themeSystemTitle: '跟随系统',
    themeLightTitle: '浅色',
    themeDarkTitle: '深色',
    searchLoading: '正在加载索引…',
    searchUnavailable: '搜索暂不可用。重新打开搜索以重试。',
    searchEmpty: '输入关键字以搜索指南及其中的命令。',
    searchNoMatches: '未找到“{query}”的匹配项。',
  },
};

function localeInfo(name) {
  const raw = localeConfigs[name] || {};
  const normalized = name === 'en' ? '' : name;
  return {
    name,
    htmlLang: raw.htmlLang || (name === 'zh' ? 'zh-CN' : name),
    output:
      typeof raw.output === 'string'
        ? raw.output.replace(/^\/+|\/+$/g, '')
        : normalized,
    languageName: raw.languageName || (name === 'zh' ? '简体中文' : 'English'),
    docsLabel: raw.docsLabel || (name === 'zh' ? '文档' : 'Docs'),
    titleSuffix: raw.titleSuffix || (name === 'zh' ? 'Myrlet 文档' : 'Myrlet Docs'),
    reference: raw.reference || null,
    chrome: CHROME[name] || CHROME.en,
  };
}

/*
 * Inline the complete mark once per page as an SVG symbol. Both paths inherit
 * `currentColor`, so switching themes recolors it without a second request
 * and without the invisible-logo flash caused by swapped background images.
 */
const brandSvg = await fs.readFile(
  path.join(repoRoot, 'assets/brand/myrlet-mark-currentcolor.svg'),
  'utf8'
);
const brandPaths = brandSvg.match(/<path\b[^>]*\/>/g);
if (!brandPaths?.length) throw new Error('Could not read the Myrlet brand mark');

const markSprite = `  <svg class="svg-sprite" aria-hidden="true" focusable="false">
    <symbol id="myrlet-mark" viewBox="0 0 100 100">
      ${brandPaths.join('\n      ')}
    </symbol>
  </svg>`;

function brandMark(size) {
  return `<svg class="brand-mark brand-mark-${size}" viewBox="0 0 100 100" aria-hidden="true" focusable="false"><use href="#myrlet-mark"></use></svg>`;
}

/*
 * Shared public-site appearance contract. Keep these snippets in sync with
 * site/index.html: the inline script resolves the stored preference before
 * first paint, and the inline controller wires the segmented control.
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

function themeSegmentHtml(chrome) {
  return `        <div class="theme-segment" role="group" aria-label="${escapeHtml(chrome.colorTheme)}">
          <button type="button" class="theme-segment-btn" data-theme-choice="system" aria-label="${escapeHtml(chrome.themeSystem)}" title="${escapeHtml(chrome.themeSystemTitle)}" aria-pressed="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8M12 17v4"/></svg>
          </button>
          <button type="button" class="theme-segment-btn" data-theme-choice="light" aria-label="${escapeHtml(chrome.themeLight)}" title="${escapeHtml(chrome.themeLightTitle)}" aria-pressed="false">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"/></svg>
          </button>
          <button type="button" class="theme-segment-btn" data-theme-choice="dark" aria-label="${escapeHtml(chrome.themeDark)}" title="${escapeHtml(chrome.themeDarkTitle)}" aria-pressed="false">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>
          </button>
        </div>`;
}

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

// Unicode-aware heading slugger. It keeps the historical ASCII output identical
// while preserving CJK letters, so Chinese headings get stable, linkable ids.
function slugify(text) {
  return text
    .toLowerCase()
    .replace(/<[^>]+>/g, '')
    .replace(/[`*_~]/g, '')
    .replace(/[^\p{L}\p{N}\s-]/gu, '')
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
    let candidate = base;
    let count = 0;
    while (ids.has(candidate)) {
      count += 1;
      candidate = `${base}-${count}`;
    }
    ids.add(candidate);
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

// Discover sections and items dynamically from configured directories. Each
// section belongs to exactly one locale; the English section excludes `zh` so
// the recursive scan cannot publish Chinese pages as English ones.
const resolvedSections = [];
const localeInfos = new Map();
for (const sec of config.sections) {
  const absDir = path.join(repoRoot, sec.dir);
  const orderList = sec.order || [];
  const slugOverrides = sec.slugOverrides || {};
  const titleOverrides = sec.titleOverrides || {};
  const locale = localeInfo(sec.locale || 'en');
  if (!localeInfos.has(locale.name)) localeInfos.set(locale.name, locale);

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

  // Optional navigation groups. `order` still drives the flat pager and search
  // order; `groups` only reorganizes the sidebar into audiences.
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

  resolvedSections.push({ title: sec.title, locale, items, groups });
}

const allItems = resolvedSections.flatMap((s) => s.items);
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

const localeItems = new Map();
for (const name of localeInfos.keys()) {
  localeItems.set(
    name,
    resolvedSections.filter((s) => s.locale.name === name).flatMap((s) => s.items)
  );
}

const unpairedSlugs = new Set(
  allItems.filter((item) => item.unpaired).map((item) => item.slug)
);

// Intentionally unpaired guides (for example an agent-only guide written in
// English) are reached from another locale through an explicit navigation
// link instead of a translated page.
const crossLocaleLinks = new Map();
for (const section of resolvedSections) {
  for (const group of section.groups) {
    for (const link of group.links) {
      if (
        typeof link.title !== 'string' ||
        !link.title.trim() ||
        typeof link.slug !== 'string' ||
        !link.slug.trim()
      ) {
        throw new Error(
          `Locale "${section.locale.name}" has an invalid cross-locale navigation link`
        );
      }
      const targetName = link.locale || 'en';
      if (targetName === section.locale.name) {
        throw new Error(
          `Locale "${section.locale.name}" cross-locale link "${link.slug}" targets itself; use a guide file`
        );
      }
      const targetItems = localeItems.get(targetName);
      if (!targetItems) {
        throw new Error(
          `Locale "${section.locale.name}" cross-locale link targets unknown locale "${targetName}"`
        );
      }
      const target = targetItems.find((item) => item.slug === link.slug);
      if (!target) {
        throw new Error(
          `Locale "${section.locale.name}" cross-locale link targets missing guide "${link.slug}" in "${targetName}"`
        );
      }
      if (!crossLocaleLinks.has(section.locale.name)) {
        crossLocaleLinks.set(section.locale.name, new Set());
      }
      crossLocaleLinks.get(section.locale.name).add(link.slug);
    }
  }
}

// Every locale must publish the same paired guide slugs. Declared unpaired
// guides are exempt from the mirror check but must be reachable by navigation.
if (localeItems.size > 1) {
  const primaryName = localeItems.keys().next().value;
  const primarySlugs = new Set(localeItems.get(primaryName).map((item) => item.slug));
  if (!primarySlugs.has('index')) {
    throw new Error(`Locale "${primaryName}" has no index page; set an indexFile that exists`);
  }
  for (const slug of unpairedSlugs) {
    if (!primarySlugs.has(slug)) {
      throw new Error(`Unpaired guide "${slug}" is not published by "${primaryName}"`);
    }
  }
  const pairedSlugs = new Set([...primarySlugs].filter((slug) => !unpairedSlugs.has(slug)));
  for (const [name, items] of localeItems) {
    const slugs = new Set(items.map((item) => item.slug));
    if (name === primaryName) {
      const unexpected = [...slugs].filter(
        (slug) => !pairedSlugs.has(slug) && !unpairedSlugs.has(slug)
      );
      if (unexpected.length > 0) {
        throw new Error(
          `Locale "${name}" publishes undeclared guides: ${unexpected.join(', ')}`
        );
      }
      continue;
    }
    const missing = [...pairedSlugs].filter((slug) => !slugs.has(slug));
    const extra = [...slugs].filter((slug) => !pairedSlugs.has(slug));
    if (missing.length > 0 || extra.length > 0) {
      const parts = [];
      if (missing.length > 0) parts.push(`missing ${missing.join(', ')}`);
      if (extra.length > 0) parts.push(`unexpected ${extra.join(', ')}`);
      throw new Error(
        `Locale "${name}" must mirror every paired guide slug of "${primaryName}": ${parts.join('; ')}`
      );
    }
    if (!slugs.has('index')) {
      throw new Error(`Locale "${name}" has no index page; set an indexFile that exists`);
    }
    for (const slug of unpairedSlugs) {
      if (!crossLocaleLinks.get(name)?.has(slug)) {
        throw new Error(
          `Locale "${name}" navigation must link to the unpaired "${slug}" guide`
        );
      }
    }
  }
}

// Navigation groups must describe the same paired guide membership in every
// locale, even though their titles are localized. Unpaired guides are reached
// through cross-locale links and do not participate in this mirror check.
if (localeItems.size > 1) {
  const primaryName = localeItems.keys().next().value;
  const groupSignature = (name) =>
    resolvedSections
      .filter((section) => section.locale.name === name)
      .flatMap((section) =>
        section.groups.map((group) =>
          group.items
            .filter((item) => !item.unpaired)
            .map((item) => item.slug)
            .sort()
            .join(',')
        )
      );
  const referenceSignature = groupSignature(primaryName);
  for (const name of localeItems.keys()) {
    const signature = groupSignature(name);
    if (
      signature.length !== referenceSignature.length ||
      signature.some((value, index) => value !== referenceSignature[index])
    ) {
      throw new Error(
        `Locale "${name}" navigation groups must mirror "${primaryName}"`
      );
    }
  }
}

// Technical Reference entries are navigation-only links to authoritative
// sources. Validate that they exist and that every locale lists the same set.
const referencePaths = new Map();
for (const info of localeInfos.values()) {
  const reference = info.reference;
  if (!reference) continue;
  if (
    typeof reference.title !== 'string' ||
    !reference.title.trim() ||
    !Array.isArray(reference.links)
  ) {
    throw new Error(`Locale "${info.name}" has an invalid Technical Reference block`);
  }
  const paths = [];
  for (const link of reference.links) {
    if (
      typeof link.title !== 'string' ||
      !link.title.trim() ||
      typeof link.path !== 'string' ||
      !link.path.trim()
    ) {
      throw new Error(`Locale "${info.name}" has an invalid Technical Reference link`);
    }
    try {
      await fs.stat(path.join(repoRoot, link.path));
    } catch {
      throw new Error(
        `Locale "${info.name}" Technical Reference points at a missing source: ${link.path}`
      );
    }
    paths.push(link.path);
  }
  referencePaths.set(info.name, paths.sort());
}
if (referencePaths.size > 1) {
  const [referenceName, referenceList] = referencePaths.entries().next().value;
  for (const [name, paths] of referencePaths) {
    if (paths.join('\n') !== referenceList.join('\n')) {
      throw new Error(
        `Locale "${name}" Technical Reference must list the same sources as "${referenceName}"`
      );
    }
  }
}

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
function relativeUrl(fromItem, toItem) {
  let rel = path.posix.relative(pageDir(fromItem), itemPagePath(toItem));
  if (rel === '') return './';
  if (!rel.startsWith('.')) rel = `./${rel}`;
  if (toItem.slug === 'index' && !rel.endsWith('/')) rel += '/';
  return rel;
}

// `llms.txt` is a standalone entry point for agents, so its links are absolute.
// `siteOrigin` is optional: without it the build keeps the relative fallback.
function publicDocHref(item) {
  const rel = itemPagePath(item);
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
        const targetAnchors = sourceToItem.has(resolved)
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

function resolveLink(href, item) {
  if (!href || href.startsWith('http://') || href.startsWith('https://') || href.startsWith('#') || href.startsWith('mailto:')) {
    return { href, external: href.startsWith('http') };
  }
  const [rawPath, hash] = href.split('#');
  const resolved = path.posix.normalize(
    path.posix.join(path.posix.dirname(item.source), rawPath)
  );
  const suffix = hash ? `#${hash}` : '';

  const target = sourceToItem.get(resolved);
  if (target) {
    return { href: `${relativeUrl(item, target)}${suffix}`, external: false };
  }
  return {
    href: `${config.githubRepo}/${resolved}${suffix}`,
    external: true,
  };
}

function renderInline(text, item) {
  const tokens = [];
  let work = text.replace(/`([^`]+)`/g, (_, code) => {
    const idx = tokens.length;
    tokens.push(`<code>${escapeHtml(code)}</code>`);
    return `\u0000T${idx}\u0000`;
  });

  work = escapeHtml(work);

  work = work.replace(/\[([^\]]+)\]\(([^)\s]+)(?:\s+&quot;(.*?)&quot;)?\)/g, (_, label, url, title) => {
    const { href, external } = resolveLink(unescapeHtml(url.trim()), item);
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

function renderMarkdown(rawMd, item) {
  const lines = stripFrontmatter(rawMd).replace(/\r\n/g, '\n').split('\n');
  const toc = [];
  const bodyHtml = renderBlocks(lines, item, toc, new Map());
  return { bodyHtml, toc };
}

function renderBlocks(lines, item, toc, usedIds) {
  function uniqueId(base) {
    let candidate = base;
    let count = 0;
    while (usedIds.has(candidate)) {
      count += 1;
      candidate = `${base}-${count}`;
    }
    usedIds.set(candidate, true);
    return candidate;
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
        `<div class="code-block"><div class="code-block-bar"><span>${escapeHtml(lang)}</span><button type="button" class="code-copy-btn" aria-live="polite">${escapeHtml(item.locale.chrome.copy)}</button></div><pre><code>${escapeHtml(codeLines.join('\n'))}</code></pre></div>`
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
      const rendered = renderInline(rawText, item);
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
      html.push(`<blockquote><p>${renderInline(qLines.join(' '), item)}</p></blockquote>`);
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
      const thead = `<thead><tr>${headers.map((h) => `<th>${renderInline(h, item)}</th>`).join('')}</tr></thead>`;
      const tbody = `<tbody>${rows
        .map((r) => `<tr>${r.map((c) => `<td>${renderInline(c, item)}</td>`).join('')}</tr>`)
        .join('')}</tbody>`;
      html.push(`<div class="table-wrap"><table>${thead}${tbody}</table></div>`);
      continue;
    }

    if (listMarker.test(line)) {
      const list = renderList(lines, i, content => renderBlocks(content, item, toc, usedIds));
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
    html.push(`<p>${renderInline(pLines.join(' '), item)}</p>`);
  }
  return html.join('\n');
}

function buildSidebar(currentItem) {
  const groups = resolvedSections
    .filter((sec) => sec.locale.name === currentItem.locale.name)
    .flatMap((sec) => sec.groups)
    .map((group) => {
      const guideLinks = group.items
        .map((item) => {
          const active = item === currentItem ? ' is-active' : '';
          const aria = item === currentItem ? ' aria-current="page"' : '';
          return `<a class="side-link${active}" href="${escapeHtml(relativeUrl(currentItem, item))}"${aria}>${escapeHtml(item.title)}</a>`;
        })
        .join('\n');
      const crossLinks = group.links
        .map((link) => {
          const target = (localeItems.get(link.locale || 'en') || []).find(
            (entry) => entry.slug === link.slug
          );
          if (!target) return '';
          return `<a class="side-link side-link-other-locale" href="${escapeHtml(relativeUrl(currentItem, target))}" hreflang="${escapeHtml(target.locale.htmlLang)}" lang="${escapeHtml(target.locale.htmlLang)}">${escapeHtml(link.title)}&#8288;<span class="side-external-mark" aria-hidden="true">&nbsp;↗</span></a>`;
        })
        .filter(Boolean)
        .join('\n');
      const links = [guideLinks, crossLinks].filter(Boolean).join('\n');
      return `<div class="side-group"><div class="side-title">${escapeHtml(group.title)}</div>${links}</div>`;
    });

  const reference = currentItem.locale.reference;
  if (reference) {
    const links = reference.links
      .map(
        (link) =>
          `<a class="side-link side-link-external" href="${escapeHtml(`${config.githubRepo}/${link.path}`)}" target="_blank" rel="noopener noreferrer">${escapeHtml(link.title)}&#8288;<span class="side-external-mark" aria-hidden="true">&nbsp;↗</span></a>`
      )
      .join('\n');
    groups.push(
      `<div class="side-group side-group-reference"><div class="side-title">${escapeHtml(reference.title)}</div>${links}</div>`
    );
  }
  return groups.join('\n');
}

// A language switch appears only for genuine translation pairs. An unpaired,
// English-only guide has no counterpart to switch to.
function languageSwitchHtml(item) {
  if (item.unpaired) return '';
  const links = [...localeInfos.values()]
    .map((info) => {
      const target = (localeItems.get(info.name) || []).find(
        (entry) => entry.slug === item.slug
      );
      if (!target) return '';
      const active = info.name === item.locale.name;
      const attrs = active
        ? ' class="lang-link is-active" aria-current="page"'
        : ' class="lang-link"';
      return `<a${attrs} href="${escapeHtml(relativeUrl(item, target))}" hreflang="${escapeHtml(info.htmlLang)}" lang="${escapeHtml(info.htmlLang)}">${escapeHtml(info.languageName)}</a>`;
    })
    .filter(Boolean)
    .join('');
  if (links.length < 2) return '';
  return `<nav class="lang-switch" aria-label="${escapeHtml(item.locale.chrome.langSwitchLabel)}">${links}</nav>`;
}

function buildPageHtml(item, bodyHtml, toc) {
  const chrome = item.locale.chrome;
  const localeOrder = localeItems.get(item.locale.name);
  const idx = localeOrder.indexOf(item);
  const prev = idx > 0 ? localeOrder[idx - 1] : null;
  const next = idx < localeOrder.length - 1 ? localeOrder[idx + 1] : null;
  const sidebarHtml = buildSidebar(item);
  const languageHtml = languageSwitchHtml(item);

  // Asset URLs are relative to the generated page. Chinese pages live one
  // directory deeper (`docs/zh/`), so shared assets need an extra `../`.
  const depth = item.locale.output ? item.locale.output.split('/').filter(Boolean).length : 0;
  const assetPrefix = '../'.repeat(1 + depth);
  const homeHref = assetPrefix;
  const indexItem = localeOrder.find((entry) => entry.slug === 'index') || localeOrder[0];
  const docsHref = relativeUrl(item, indexItem);

  const tocHtml =
    toc.length > 0
      ? toc
          .map(
            (h) =>
              `<a class="toc-link toc-l${h.level}" href="#${escapeHtml(h.id)}">${escapeHtml(h.text)}</a>`
          )
          .join('\n')
      : `<span class="toc-empty">${escapeHtml(chrome.singleSection)}</span>`;

  const pagerHtml = `<nav class="doc-pager" aria-label="${escapeHtml(chrome.pagerAria)}">
    ${prev ? `<a class="pager-card" href="${escapeHtml(relativeUrl(item, prev))}"><span class="pager-dir">${escapeHtml(chrome.previous)}</span><span class="pager-title">${escapeHtml(prev.title)}</span></a>` : '<span></span>'}
    ${next ? `<a class="pager-card pager-next" href="${escapeHtml(relativeUrl(item, next))}"><span class="pager-dir">${escapeHtml(chrome.next)}</span><span class="pager-title">${escapeHtml(next.title)}</span></a>` : '<span></span>'}
  </nav>`;

  const rawJson = JSON.stringify(item.rawMd).replace(/</g, '\\u003c');
  const copyStrings = JSON.stringify({
    copied: chrome.copied,
    copyFailed: chrome.copyFailed,
    copy: chrome.copy,
    copyMarkdown: chrome.copyMarkdown,
  }).replace(/</g, '\\u003c');
  const searchI18n = JSON.stringify({
    loading: chrome.searchLoading,
    unavailable: chrome.searchUnavailable,
    empty: chrome.searchEmpty,
    noMatchesTemplate: chrome.searchNoMatches,
  }).replace(/</g, '\\u003c');

  const origin =
    typeof config.siteOrigin === 'string'
      ? config.siteOrigin.replace(/\/+$/, '')
      : '';
  const canonicalHref = origin ? publicDocHref(item) : '';
  const alternateTags = [];
  if (origin && !item.unpaired) {
    let enHref = '';
    for (const info of localeInfos.values()) {
      const target = (localeItems.get(info.name) || []).find(
        (entry) => entry.slug === item.slug
      );
      if (!target) continue;
      const href = publicDocHref(target);
      if (info.name === 'en') enHref = href;
      alternateTags.push(
        `  <link rel="alternate" hreflang="${escapeHtml(info.htmlLang)}" href="${escapeHtml(href)}">`
      );
    }
    if (enHref && alternateTags.length > 1) {
      alternateTags.push(
        `  <link rel="alternate" hreflang="x-default" href="${escapeHtml(enHref)}">`
      );
    }
  }
  const seoMetaLines = [
    canonicalHref ? `  <link rel="canonical" href="${escapeHtml(canonicalHref)}">` : '',
    ...alternateTags,
    `  <meta property="og:type" content="article">`,
    `  <meta property="og:site_name" content="Myrlet">`,
    `  <meta property="og:title" content="${escapeHtml(item.title)} — ${escapeHtml(item.locale.titleSuffix)}">`,
    `  <meta property="og:description" content="${escapeHtml(item.summary)}">`,
    canonicalHref ? `  <meta property="og:url" content="${escapeHtml(canonicalHref)}">` : '',
    origin ? `  <meta property="og:image" content="${escapeHtml(`${origin}/assets/myrlet-social.png`)}">` : '',
    `  <meta name="twitter:card" content="summary_large_image">`,
  ].filter(Boolean);

  return `<!DOCTYPE html>
<html lang="${escapeHtml(item.locale.htmlLang)}">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>${escapeHtml(item.title)} — ${escapeHtml(item.locale.titleSuffix)}</title>
  <meta name="description" content="${escapeHtml(item.summary)}">
${seoMetaLines.join('\n')}
  <meta name="color-scheme" content="light dark">
  <meta name="theme-color" content="#f6f2e5" media="(prefers-color-scheme: light)">
  <meta name="theme-color" content="#0c1511" media="(prefers-color-scheme: dark)">
  <link rel="icon" type="image/png" sizes="16x16" href="${assetPrefix}assets/favicon-16.png" />
  <link rel="icon" type="image/png" sizes="32x32" href="${assetPrefix}assets/favicon-32.png" />
  <link rel="icon" type="image/svg+xml" sizes="any" href="${assetPrefix}assets/favicon.svg" />
  <link rel="apple-touch-icon" sizes="180x180" href="${assetPrefix}assets/apple-touch-icon-180.png" />
${themeInitScript}
  <link rel="preload" href="${assetPrefix}assets/geist.woff2" as="font" type="font/woff2" crossorigin>
  <link rel="stylesheet" href="${assetPrefix}styles.css">
  <link rel="stylesheet" href="${assetPrefix}docs.css">
</head>
<body class="docs-page">
${markSprite}
  <a class="skip" href="#myrlet-guide">${escapeHtml(chrome.skip)}</a>
  <header class="topbar" id="top">
    <div class="docs-topbar-inner">
      <div class="topbar-left">
        <a class="brand" href="${homeHref}" aria-label="${escapeHtml(chrome.brandHome)}">
          ${brandMark(22)}
          <span class="brand-name">Myrlet</span>
        </a>
        <span class="topbar-sep">/</span>
        <a class="topbar-docs-label" href="${escapeHtml(docsHref)}">${escapeHtml(item.locale.docsLabel)}</a>
      </div>
      <div class="topbar-actions">
        <button type="button" class="search-open" id="search-open" aria-label="${escapeHtml(chrome.searchAria)}" aria-haspopup="dialog" aria-controls="search-dialog">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/></svg>
          <span class="search-open-label">${escapeHtml(chrome.searchAria)}</span>
          <kbd class="search-kbd">Ctrl K</kbd>
        </button>
${languageHtml}
${themeSegmentHtml(chrome)}
        <a class="btn btn-ghost btn-sm topbar-llms-link" href="${assetPrefix}llms.txt">llms.txt</a>
        <a class="repo-link" href="https://github.com/myrlet/myrlet">GitHub ↗</a>
      </div>
    </div>
  </header>

  <dialog class="search-dialog" id="search-dialog" aria-label="${escapeHtml(chrome.searchAria)}">
    <div class="search-form">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/></svg>
      <input class="search-input" id="search-input" type="text" inputmode="search" aria-label="${escapeHtml(chrome.searchAria)}" placeholder="${escapeHtml(chrome.searchPlaceholder)}" autocomplete="off" role="combobox" aria-expanded="false" aria-controls="search-results" aria-describedby="search-hint" aria-autocomplete="list">
      <button type="button" class="search-close" aria-label="${escapeHtml(chrome.close)}">×</button>
    </div>
    <p class="search-empty" id="search-status" role="status"></p>
    <div class="search-results" id="search-results" hidden role="listbox" aria-label="${escapeHtml(chrome.searchResults)}"></div>
    <p class="search-hint" id="search-hint">${escapeHtml(chrome.searchHint)}</p>
  </dialog>

  <div class="docs-layout">
    <aside class="docs-sidebar" id="docs-sidebar" aria-label="${escapeHtml(chrome.navAria)}">
      <button type="button" class="docs-sidebar-toggle" id="docs-sidebar-toggle" aria-expanded="false" aria-controls="docs-sidebar-content">
        <span class="docs-sidebar-toggle-label">${escapeHtml(chrome.guides)}</span>
        <span class="docs-sidebar-toggle-chev" aria-hidden="true">▾</span>
      </button>
      <div class="docs-sidebar-content" id="docs-sidebar-content">
        ${sidebarHtml}
        <div class="side-resources">
          <a href="${assetPrefix}llms.txt">llms.txt</a>
          <a href="https://github.com/myrlet/myrlet">GitHub ↗</a>
        </div>
      </div>
    </aside>

    <div class="doc-tools">
      ${toc.length ? `<details class="compact-toc">
        <summary>${escapeHtml(chrome.onThisPage)}</summary>
        <nav>${tocHtml}</nav>
      </details>` : ''}
      <div class="doc-meta-actions">
        <button type="button" class="btn btn-secondary btn-sm" id="copy-md-btn" aria-live="polite">${escapeHtml(chrome.copyMarkdown)}</button>
        <a class="btn btn-ghost btn-sm" title="${escapeHtml(item.source)}" href="${escapeHtml(`${config.githubRepo}/${item.source}`)}" target="_blank" rel="noopener noreferrer">${escapeHtml(chrome.source)} ↗</a>
      </div>
      <aside class="docs-toc" aria-label="${escapeHtml(chrome.onThisPage)}">
        <div class="toc-heading">${escapeHtml(chrome.onThisPage)}</div>
        <nav class="toc-nav">
          ${tocHtml}
        </nav>
      </aside>
    </div>

    <main class="docs-main" id="myrlet-guide" tabindex="-1">
      <article class="doc-prose">
        ${bodyHtml}
      </article>

      ${pagerHtml}
    </main>
  </div>

${themeControllerScript}
  <script>
    (() => {
      const sidebar = document.getElementById('docs-sidebar');
      const sidebarToggle = document.getElementById('docs-sidebar-toggle');
      if (sidebar && sidebarToggle) {
        const setOpen = (open) => {
          sidebar.dataset.open = open ? 'true' : 'false';
          sidebarToggle.setAttribute('aria-expanded', String(open));
        };
        sidebarToggle.addEventListener('click', () => {
          setOpen(sidebar.dataset.open !== 'true');
        });
        sidebar.addEventListener('keydown', (event) => {
          if (event.key === 'Escape' && sidebar.dataset.open === 'true') {
            event.preventDefault();
            setOpen(false);
            sidebarToggle.focus();
          }
        });
      }
      const compactToc = document.querySelector('.compact-toc');
      compactToc?.addEventListener('click', (event) => {
        if (event.target.closest('a')) compactToc.open = false;
      });
      // A deep link or a scrollbar jump can land between two distant headings.
      // Track the last heading above the reading line in both outlines.
      const headings = [...document.querySelectorAll('.doc-prose h2, .doc-prose h3')];
      if (headings.length) {
        const links = [...document.querySelectorAll('.toc-link')];
        let current;
        const trackHeading = () => {
          const line = parseFloat(getComputedStyle(headings[0]).scrollMarginTop) + 1;
          // A short final section cannot scroll all the way up to the reading line.
          const atEnd = scrollY > 0 && scrollY + innerHeight >= document.documentElement.scrollHeight - 1;
          const target = atEnd && document.querySelector('.doc-prose :is(h2, h3):target');
          const heading = atEnd
            ? (target && target.getBoundingClientRect().top >= line - 1 ? target : headings.at(-1))
            : headings.findLast(h => h.getBoundingClientRect().top <= line) || headings[0];
          if (heading === current) return;
          current = heading;
          for (const link of links) {
            const active = link.getAttribute('href') === '#' + heading.id;
            link.classList.toggle('is-active', active);
            if (active) link.setAttribute('aria-current', 'location');
            else link.removeAttribute('aria-current');
          }
        };
        window.addEventListener('scroll', trackHeading, { passive: true });
        window.addEventListener('resize', trackHeading);
        window.addEventListener('hashchange', trackHeading);
        document.fonts.ready.then(trackHeading);
      }

      // Only add a tab stop when there is more content to pan to.
      if ('ResizeObserver' in window) {
        const overflow = new ResizeObserver(entries => {
          for (const { target } of entries) {
            if (target.scrollWidth > target.clientWidth) target.tabIndex = 0;
            else target.removeAttribute('tabindex');
          }
        });
        document.querySelectorAll('.code-block pre, .table-wrap').forEach(el => overflow.observe(el));
      }
      const rawMarkdown = ${rawJson};
      const strings = ${copyStrings};
      const copyMdBtn = document.getElementById('copy-md-btn');
      if (copyMdBtn) {
        copyMdBtn.addEventListener('click', async () => {
          try {
            await navigator.clipboard.writeText(rawMarkdown);
            copyMdBtn.textContent = strings.copied;
            setTimeout(() => { copyMdBtn.textContent = strings.copyMarkdown; }, 1800);
          } catch {
            copyMdBtn.textContent = strings.copyFailed;
          }
        });
      }
      document.querySelectorAll('.code-copy-btn').forEach((btn) => {
        btn.addEventListener('click', async () => {
          const code = btn.closest('.code-block')?.querySelector('code')?.textContent || '';
          try {
            await navigator.clipboard.writeText(code);
            btn.textContent = strings.copied;
            setTimeout(() => { btn.textContent = strings.copy; }, 1500);
          } catch {
            btn.textContent = strings.copyFailed;
          }
        });
      });
    })();
  </script>
  <script>window.__MYRLET_DOCS_I18N__ = ${searchI18n};</script>
  <script src="${assetPrefix}search.js" defer></script>
</body>
</html>`;
}

// Clean and rebuild output directory so removed docs disappear automatically
await fs.rm(outDir, { recursive: true, force: true });
await fs.mkdir(outDir, { recursive: true });

const localeSearchPages = new Map([...localeInfos.keys()].map((name) => [name, []]));

for (const item of allItems) {
  const { bodyHtml, toc } = renderMarkdown(item.rawMd, item);
  const html = buildPageHtml(item, bodyHtml, toc);
  const targetDir = item.locale.output ? path.join(outDir, item.locale.output) : outDir;
  await fs.mkdir(targetDir, { recursive: true });
  await fs.writeFile(path.join(targetDir, `${item.slug}.html`), html, 'utf8');
  localeSearchPages.get(item.locale.name).push({
    slug: item.slug,
    title: item.title,
    section: item.section,
    summary: item.summary,
    headings: toc.map((heading) => ({ id: heading.id, text: heading.text })),
    text: plainTextMarkdown(item.rawMd).slice(0, 30000),
  });
}

// Each locale publishes its own index so search never mixes languages.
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

const siteOrigin =
  typeof config.siteOrigin === 'string'
    ? config.siteOrigin.replace(/\/+$/, '')
    : '';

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
      `- [${item.title}](${publicDocHref(item)}): ${item.summary} (source: ${config.githubRepo}/${item.source})`
    );
  }
  llmsLines.push('');
}

await fs.writeFile(path.join(__dirname, 'llms.txt'), llmsLines.join('\n'), 'utf8');

const sitemapUrls = [
  ...(siteOrigin ? [`${siteOrigin}/`] : []),
  ...allItems.map((item) => publicDocHref(item)),
].filter((href) => href.startsWith('http://') || href.startsWith('https://'));

const sitemapXml = [
  '<?xml version="1.0" encoding="UTF-8"?>',
  '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
  ...sitemapUrls.map((href) => `  <url><loc>${escapeHtml(href)}</loc></url>`),
  '</urlset>',
  '',
].join('\n');
await fs.writeFile(path.join(__dirname, 'sitemap.xml'), sitemapXml, 'utf8');

const robotsTxt = [
  'User-agent: *',
  'Allow: /',
  ...(siteOrigin ? [`Sitemap: ${siteOrigin}/sitemap.xml`] : []),
  '',
].join('\n');
await fs.writeFile(path.join(__dirname, 'robots.txt'), robotsTxt, 'utf8');

console.log(
  `Built ${allItems.length} guide pages across ${localeInfos.size} locale(s) into site/docs/ and generated site/llms.txt, site/sitemap.xml, site/robots.txt`
);
