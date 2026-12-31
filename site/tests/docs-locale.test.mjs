/**
 * Locale coverage for the generated public documentation.
 *
 * Run `node site/build-docs.mjs` first; without generated pages the suite skips
 * with a clear message, matching generated-links.test.mjs. These checks make a
 * missing translation, a wrong search language, or a broken language switch a
 * CI failure rather than a silent dead end.
 */

import assert from 'node:assert/strict';
import { readFile, stat } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const siteRoot = fileURLToPath(new URL('..', import.meta.url));
const docsRoot = path.join(siteRoot, 'docs');
const config = JSON.parse(await readFile(path.join(siteRoot, 'docs-config.json'), 'utf8'));

function localeMeta(name) {
  const raw = config.locales?.[name] || {};
  const output = (
    typeof raw.output === 'string' ? raw.output : name === 'en' ? '' : name
  ).replace(/^\/+|\/+$/g, '');
  return {
    name,
    output,
    htmlLang: raw.htmlLang || (name === 'zh' ? 'zh-CN' : name),
    languageName: raw.languageName || (name === 'zh' ? '简体中文' : 'English'),
  };
}

// One section per locale in the shipped config; keep the grouping generic.
const locales = new Map();
for (const section of config.sections) {
  const name = section.locale || 'en';
  const meta = localeMeta(name);
  if (!locales.has(name)) {
    locales.set(name, {
      ...meta,
      title: section.title,
      indexFile: section.indexFile,
      items: [],
      groups: [],
      unpaired: new Set(),
      reference: config.locales?.[name]?.reference || null,
    });
  }
  const locale = locales.get(name);
  const unpaired = new Set(section.unpaired || []);
  const itemsByFile = new Map();
  for (const file of section.order || []) {
    const item = {
      file,
      slug: file === section.indexFile ? 'index' : file.replace(/\.md$/i, '').replace(/\//g, '-'),
      unpaired: unpaired.has(file),
    };
    locale.items.push(item);
    itemsByFile.set(file, item);
    if (item.unpaired) locale.unpaired.add(item.slug);
  }
  const groups =
    Array.isArray(section.groups) && section.groups.length > 0
      ? section.groups
      : [{ title: section.title, files: section.order || [] }];
  for (const group of groups) {
    locale.groups.push({
      title: group.title,
      items: group.files.map((file) => itemsByFile.get(file)),
      links: Array.isArray(group.links) ? group.links : [],
    });
  }
}

function itemFor(locale, slug) {
  return locale.items.find((item) => item.slug === slug);
}

// Relative clean URL from one generated page to another locale's guide page.
function crossLocaleHref(fromLocale, fromSlug, toLocale, toSlug) {
  const fromFile = pageFile(fromLocale, fromSlug);
  const toFile = pageFile(toLocale, toSlug);
  let rel = path.posix.relative(path.posix.dirname(fromFile), toFile).replace(/\.html$/, '');
  if (rel === '') return './';
  if (!rel.startsWith('.')) rel = `./${rel}`;
  return rel;
}

function sectionBySlug(locale) {
  const map = new Map();
  for (const group of locale.groups) {
    for (const item of group.items) map.set(item.slug, group.title);
  }
  return map;
}

function pageFile(locale, slug) {
  return locale.output ? `${locale.output}/${slug}.html` : `${slug}.html`;
}

function readPage(file) {
  return readFile(path.join(docsRoot, file), 'utf8');
}

async function pageExists(file) {
  try {
    return (await stat(path.join(docsRoot, file))).isFile();
  } catch {
    return false;
  }
}

function resolvePageHref(fromFile, href) {
  const dir = path.posix.dirname(fromFile);
  if (href.endsWith('/')) return path.posix.normalize(path.posix.join(dir, href, 'index.html'));
  return path.posix.normalize(path.posix.join(dir, `${href}.html`));
}

function languageLinks(html) {
  const nav = html.match(/<nav class="lang-switch"[\s\S]*?<\/nav>/)?.[0] || '';
  return [...nav.matchAll(/<a\b([^>]*)>([^<]*)<\/a>/g)].map((match) => {
    const attrs = match[1];
    return {
      href: attrs.match(/href="([^"]*)"/)?.[1] || '',
      hreflang: attrs.match(/hreflang="([^"]*)"/)?.[1] || '',
      active: /aria-current="page"/.test(attrs),
      label: match[2],
    };
  });
}

let built = false;
try {
  built = (await stat(path.join(docsRoot, 'index.html'))).isFile();
} catch {
  built = false;
}
const skip = built ? false : 'site/docs has no generated pages; run `node site/build-docs.mjs` first';

test('locales publish every paired guide and link declared English-only guides', { skip }, async () => {
  const primaryName = locales.keys().next().value;
  const primary = locales.get(primaryName);
  const unpaired = primary.unpaired;
  const paired = new Set(
    primary.items.map((item) => item.slug).filter((slug) => !unpaired.has(slug))
  );
  for (const locale of locales.values()) {
    const slugs = new Set(locale.items.map((item) => item.slug));
    for (const item of locale.items) {
      assert.ok(
        await pageExists(pageFile(locale, item.slug)),
        `${locale.name}: missing generated page ${pageFile(locale, item.slug)}`
      );
    }
    assert.ok(slugs.has('index'), `${locale.name}: no start page (indexFile missing)`);
    if (locale.name === primaryName) {
      for (const slug of paired) assert.ok(slugs.has(slug), `${primaryName}: missing paired ${slug}`);
    } else {
      assert.deepEqual(
        [...slugs],
        [...paired],
        `${locale.name}: paired guide order must mirror ${primaryName}`
      );
      const sidebar = lang => lang.groups.map(group =>
        group.items.filter(item => !item.unpaired).map(item => item.slug)
      );
      assert.deepEqual(sidebar(locale), sidebar(primary), `${locale.name}: paired sidebar groups differ`);
      for (const slug of unpaired) {
        assert.ok(
          !slugs.has(slug),
          `${locale.name}: ${slug} is declared English-only but has a translated page`
        );
        assert.ok(
          locale.groups.some((group) =>
            group.links.some(
              (link) => (link.locale || 'en') === primaryName && link.slug === slug
            )
          ),
          `${locale.name}: navigation must link to English-only ${slug}`
        );
      }
    }
  }
});

test('html lang, title suffix, and shared asset depth follow the locale', { skip }, async () => {
  for (const locale of locales.values()) {
    const file = pageFile(locale, 'index');
    const html = await readPage(file);
    assert.match(html, new RegExp(`<html lang="${locale.htmlLang}">`));
    const depth = locale.output ? locale.output.split('/').filter(Boolean).length : 0;
    const prefix = '../'.repeat(1 + depth);
    assert.ok(
      html.includes(`href="${prefix}styles.css"`),
      `${locale.name}: stylesheet must resolve from ${file}`
    );
    assert.ok(
      html.includes(`href="${prefix}docs.css"`),
      `${locale.name}: docs stylesheet must resolve from ${file}`
    );
    assert.ok(
      html.includes(`src="${prefix}search.js"`),
      `${locale.name}: search script must resolve from ${file}`
    );
  }
});

test('each guide uses local typography, localized controls and matching outlines', { skip }, async () => {
  for (const locale of locales.values()) {
    const label = locale.name === 'zh' ? '复制' : 'Copy';
    for (const item of locale.items) {
      const file = pageFile(locale, item.slug);
      const html = await readPage(file);
      assert.equal((html.match(/<use href="#myrlet-mark"/g) || []).length, 1, `${file}: expected only the header mark`);
      assert.doesNotMatch(html, /fonts\.(googleapis|gstatic)\.com/);
      assert.match(html, /href="(\.\.\/)+assets\/geist\.woff2"/);
      for (const button of html.matchAll(/class="code-copy-btn"[^>]*>([^<]+)</g)) {
        assert.equal(button[1], label, `${file}: wrong copy action`);
      }
      const outline = (tag) => [...(tag || '').matchAll(/class="toc-link [^"]+" href="([^"]+)"/g)].map(m => m[1]);
      const desktop = html.match(/<aside class="docs-toc"[\s\S]*?<\/aside>/)?.[0];
      const mobile = html.match(/<details class="compact-toc"[\s\S]*?<\/details>/)?.[0];
      assert.deepEqual(outline(mobile), outline(desktop), `${file}: outline links differ`);
    }
  }
});

test('only genuine translation pairs show the language switch', { skip }, async () => {
  const byLang = new Map([...locales.values()].map((locale) => [locale.htmlLang, locale]));
  for (const locale of locales.values()) {
    for (const item of locale.items) {
      const file = pageFile(locale, item.slug);
      const html = await readPage(file);
      const links = languageLinks(html);
      if (item.unpaired) {
        assert.equal(links.length, 0, `${file}: English-only guide must not show a language switch`);
        assert.doesNotMatch(html, /<nav class="lang-switch"/, `${file}: unexpected switch`);
        continue;
      }
      assert.equal(
        links.length,
        locales.size,
        `${file}: expected one language link per locale, got ${links.length}`
      );
      for (const link of links) {
        const targetLocale = byLang.get(link.hreflang);
        assert.ok(targetLocale, `${file}: unknown hreflang ${link.hreflang}`);
        assert.equal(link.active, targetLocale.name === locale.name, `${file}: wrong active language`);
        assert.equal(link.label, targetLocale.languageName, `${file}: wrong language label`);
        const targetFile = resolvePageHref(file, link.href);
        assert.ok(await pageExists(targetFile), `${file}: switch target ${link.href} is missing`);
        const target = locales.get(targetLocale.name);
        assert.equal(
          targetFile,
          pageFile(target, item.slug),
          `${file}: switch must land on the exact counterpart, not ${targetFile}`
        );
        const backLinks = languageLinks(await readPage(targetFile));
        assert.ok(
          backLinks.some((back) => resolvePageHref(targetFile, back.href) === file),
          `${file}: counterpart ${targetFile} does not switch back`
        );
      }
    }
  }
});

function decodeEntities(value) {
  return value
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');
}

function parseSidebar(html) {
  const sidebar = html.match(/<aside class="docs-sidebar"[\s\S]*?<\/aside>/)?.[0] || '';
  return [...sidebar.matchAll(
    /<div class="side-group[^"]*"><div class="side-title">([^<]*)<\/div>([\s\S]*?)<\/div>/g
  )].map((match) => ({
    title: decodeEntities(match[1]),
    hrefs: [...match[2].matchAll(/class="side-link[^"]*" href="([^"]*)"/g)].map(
      (link) => decodeEntities(link[1])
    ),
  }));
}

test('the sidebar groups guides by audience and follows the configured order', { skip }, async () => {
  for (const locale of locales.values()) {
    const groups = parseSidebar(await readPage(pageFile(locale, 'index')));
    const expectedTitles = locale.groups.map((group) => group.title);
    if (locale.reference) expectedTitles.push(locale.reference.title);
    assert.deepEqual(
      groups.map((group) => group.title),
      expectedTitles,
      `${locale.name}: wrong navigation areas`
    );
    for (let index = 0; index < locale.groups.length; index += 1) {
      const group = locale.groups[index];
      const expected = group.items.map((item) =>
        item.slug === 'index' ? './' : `./${item.slug}`
      );
      for (const link of group.links) {
        const targetLocale = locales.get(link.locale || 'en');
        const target = itemFor(targetLocale, link.slug);
        assert.ok(target, `${locale.name}: cross-locale link targets missing ${link.slug}`);
        expected.push(crossLocaleHref(locale, 'index', targetLocale, target.slug));
      }
      assert.deepEqual(
        groups[index].hrefs,
        expected,
        `${locale.name}: group "${groups[index].title}" order drifted from docs-config.json`
      );
    }
    if (locale.reference) {
      const expected = locale.reference.links.map(
        (link) => `${config.githubRepo}/${link.path}`
      );
      assert.deepEqual(
        groups.at(-1).hrefs,
        expected,
        `${locale.name}: Technical Reference links drifted`
      );
    }
  }
});

test('both locales expose User & Operator, Agent, and Technical Reference areas', { skip }, async () => {
  const expected = {
    en: {
      groups: ['User & Operator Guides', 'Agent Guides'],
      reference: 'Technical Reference',
    },
    zh: {
      groups: ['用户与运维指南', 'Agent 指南'],
      reference: '技术参考',
    },
  };
  for (const [name, locale] of locales) {
    assert.deepEqual(
      locale.groups.map((group) => group.title),
      expected[name].groups,
      `${name}: audience groups are not distinct`
    );
    assert.equal(locale.reference.title, expected[name].reference, `${name}: wrong reference title`);
    const paths = locale.reference.links.map((link) => link.path);
    for (const required of [
      'docs/architecture/README.md',
      'docs/architecture/hub-api.md',
      'docs/architecture/mcp-events.md',
      'docs/architecture/worker-protocol.md',
      'skills/myrlet/references/cli.md',
      'skills/myrlet/SKILL.md',
    ]) {
      assert.ok(paths.includes(required), `${name}: Technical Reference lacks ${required}`);
    }
    const agentGroup = locale.groups.find((group) => /Agent/.test(group.title));
    assert.ok(
      agentGroup.items.some((item) => item.slug === 'worker-harness-execution'),
      `${name}: Worker guide is not an Agent guide`
    );
    assert.ok(
      !agentGroup.links.some((entry) => entry.slug === 'worker-harness-execution'),
      `${name}: Worker guide must be paired, not cross-locale linked`
    );
  }
  const enPaths = locales.get('en').reference.links.map((link) => link.path);
  const zhPaths = locales.get('zh').reference.links.map((link) => link.path);
  assert.deepEqual(zhPaths, enPaths, 'Technical Reference sources must match across locales');
});

test('Technical Reference points at existing authoritative sources without publishing them', { skip }, async () => {
  const repoRoot = path.join(siteRoot, '..');
  for (const locale of locales.values()) {
    for (const link of locale.reference.links) {
      const source = path.join(repoRoot, link.path);
      assert.ok((await stat(source)).isFile(), `${locale.name}: missing source ${link.path}`);
      assert.ok(!link.path.startsWith('docs/guides/'), `${locale.name}: ${link.path} is a guide, not a reference`);
    }
  }
});

test('the Worker Harness guide is paired across locales and links to the Owner guide', { skip }, async () => {
  const en = locales.get('en');
  const zh = locales.get('zh');
  const workerEn = itemFor(en, 'worker-harness-execution');
  const workerZh = itemFor(zh, 'worker-harness-execution');
  const ownerEn = itemFor(en, 'agent-integration');
  const ownerZh = itemFor(zh, 'agent-integration');
  assert.ok(workerEn && !workerEn.unpaired, 'en: Worker guide must be a paired guide');
  assert.ok(workerZh && !workerZh.unpaired, 'zh: Worker guide must be a paired guide');
  assert.ok(await pageExists(pageFile(en, workerEn.slug)), 'en: missing Worker guide page');
  assert.ok(await pageExists(pageFile(zh, workerZh.slug)), 'zh: missing translated Worker guide page');
  assert.ok(ownerZh, 'zh: the human-facing Owner Agent guide must remain translated');
  assert.ok(await pageExists(pageFile(zh, ownerZh.slug)), 'zh: missing Owner Agent guide');

  const workerEnHtml = await readPage(pageFile(en, workerEn.slug));
  const workerZhHtml = await readPage(pageFile(zh, workerZh.slug));
  assert.match(workerEnHtml, /<h1 id="[^"]*">[^<]*Worker Harness/, 'en: Worker title is unclear');
  assert.match(workerZhHtml, /<h1 id="[^"]*">[^<]*Worker Harness 执行/, 'zh: Worker title is unclear');
  assert.match(workerEnHtml, /<nav class="lang-switch"/, 'en: Worker guide needs a language switch');
  assert.match(workerZhHtml, /<nav class="lang-switch"/, 'zh: Worker guide needs a language switch');
  assert.ok(
    workerEnHtml.includes('href="./agent-integration"'),
    'en: Worker guide does not link to the Owner guide'
  );
  assert.ok(
    workerZhHtml.includes('href="./agent-integration"'),
    'zh: Worker guide does not link to the Owner guide'
  );

  const zhIndex = await readPage(pageFile(zh, 'index'));
  const sidebar = zhIndex.match(/<aside class="docs-sidebar"[\s\S]*?<\/aside>/)?.[0] || '';
  assert.match(
    sidebar,
    /href="\.\/worker-harness-execution"/,
    'zh: navigation must link to the translated Worker guide'
  );
  assert.doesNotMatch(sidebar, /Worker Harness 执行（英文）/, 'zh: navigation must not mark the guide as English-only');

  for (const slug of ['tasks', 'harness-setup', 'agent-integration']) {
    const html = await readPage(pageFile(zh, slug));
    assert.ok(
      html.includes('./worker-harness-execution'),
      `zh/${slug}: missing link to the translated Worker guide`
    );
  }

  const ownerHtml = await readPage(pageFile(en, ownerEn.slug));
  assert.ok(
    ownerHtml.includes('href="./worker-harness-execution"'),
    'en: Owner guide does not link to the Worker Harness guide'
  );
});

test('guide search separates localized feedback from selectable results', { skip }, async () => {
  for (const locale of locales.values()) {
    for (const { slug } of locale.items) {
      const file = pageFile(locale, slug);
      const html = await readPage(file);
      const dialog = html.match(/<dialog [^>]*id="search-dialog"[\s\S]*?<\/dialog>/)?.[0] || '';
      assert.match(dialog, /role="combobox"[^>]*aria-expanded="false"[^>]*aria-controls="search-results"[^>]*aria-describedby="search-hint"/, file);
      assert.match(dialog, /id="search-status" role="status"><\/p>/, file);
      assert.match(dialog, /id="search-results" hidden role="listbox"[^>]*><\/div>/, file);
      assert.match(dialog, /id="search-hint">[^<]+<\/p>/, file);
      const copy = JSON.parse(html.match(/window\.__MYRLET_DOCS_I18N__ = (.+);<\/script>/)?.[1] || '{}');
      assert.match(copy.unavailable, locale.name === 'zh' ? /[一-鿿]/ : /[a-z]/i, file);
      assert.notEqual(copy.unavailable, copy.noMatchesTemplate, file);
    }
  }
});

test('search indexes stay inside their own language', { skip }, async () => {
  for (const locale of locales.values()) {
    const indexFile = locale.output ? `${locale.output}/search-index.json` : 'search-index.json';
    const index = JSON.parse(await readFile(path.join(docsRoot, indexFile), 'utf8'));
    assert.equal(index.locale, locale.name, `${indexFile}: wrong locale`);
    assert.equal(index.htmlLang, locale.htmlLang, `${indexFile}: wrong html lang`);
    const expectedSlugs = locale.items.map((item) => item.slug).sort();
    assert.deepEqual(
      index.pages.map((page) => page.slug).sort(),
      expectedSlugs,
      `${indexFile}: search leaked pages from another locale`
    );
    const sectionFor = sectionBySlug(locale);
    for (const page of index.pages) {
      assert.equal(
        page.section,
        sectionFor.get(page.slug),
        `${indexFile}: wrong section for ${page.slug}`
      );
    }
    if (locale.name !== 'en') {
      const titled = index.pages.filter((page) => /[一-鿿]/.test(page.title));
      assert.ok(titled.length > 0, `${indexFile}: titles were not translated`);
      const html = await readPage(pageFile(locale, 'index'));
      assert.ok(
        html.includes('"loading":"正在加载索引…"'),
        `${locale.name}: search UI copy was not localized`
      );
    }
  }
});

test('internal documentation never enters the localized site or llms.txt', { skip }, async () => {
  const llms = await readFile(path.join(siteRoot, 'llms.txt'), 'utf8');
  assert.doesNotMatch(llms, /docs\/architecture|docs\/contributing|docs\/design/);
  for (const locale of locales.values()) {
    for (const item of locale.items) {
      const html = await readPage(pageFile(locale, item.slug));
      assert.doesNotMatch(
        html,
        /href="(?!https?:)[^"]*docs\/(architecture|contributing|design)\//,
        `${pageFile(locale, item.slug)} published an internal document`
      );
      assert.ok(
        html.includes(`https://github.com/myrlet/myrlet/blob/main/docs/guides/${locale.output ? `${locale.output}/` : ''}${item.file}`),
        `${pageFile(locale, item.slug)} lost its GitHub source link`
      );
    }
  }
});

test('canonical URLs, alternate languages, social cards and public indexes agree', { skip }, async () => {
  const origin = config.siteOrigin;
  const url = (locale, slug) => `${origin}/docs/${locale.output ? `${locale.output}/` : ''}${slug === 'index' ? '' : slug}`;
  const guides = [];
  const sections = [];
  const card = await readFile(path.join(siteRoot, 'assets/myrlet-social.png'));
  for (const locale of locales.values()) {
    const zh = locale.name === 'zh';
    const search = JSON.parse(await readFile(path.join(docsRoot, locale.output, 'search-index.json'), 'utf8'));
    assert.equal(locale.items.length, 11);
    for (const item of locale.items) {
      const file = pageFile(locale, item.slug);
      const html = await readPage(file);
      const head = html.split('</head>')[0];
      const canonical = url(locale, item.slug);
      guides.push(canonical);
      const source = path.posix.join('docs/guides', locale.output, item.file);
      sections.push([locale.htmlLang, canonical, `${config.githubRepo}/${source}`]);
      const { title, summary } = search.pages.find(page => page.slug === item.slug);
      const scripts = [...head.matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)];
      assert.deepEqual(scripts.map(match => JSON.parse(match[1])), [{
        '@context': 'https://schema.org',
        '@type': 'TechArticle',
        '@id': canonical + '#article',
        url: canonical,
        mainEntityOfPage: canonical,
        headline: title,
        description: summary,
        inLanguage: locale.htmlLang,
        about: { '@id': origin + '/#software' },
        publisher: { '@id': origin + '/#org' },
      }], file);
      assert.deepEqual([...head.matchAll(/rel="canonical" href="([^"]+)"/g)].map(m => m[1]), [canonical], file);
      const alternates = [...head.matchAll(/rel="alternate" hreflang="([^"]+)" href="([^"]+)"/g)].map(m => m.slice(1));
      const en = url(locales.get('en'), item.slug);
      assert.deepEqual(alternates, item.unpaired ? [] : [
        ['en', en], ['zh-CN', url(locales.get('zh'), item.slug)], ['x-default', en],
      ], file);
      const meta = Object.fromEntries([...head.matchAll(/<meta (?:name|property)="([^"]+)" content="([^"]*)"/g)].map(m => m.slice(1)));
      assert.equal(meta['og:url'], canonical);
      assert.equal(meta['og:locale'], zh ? 'zh_CN' : 'en_US');
      assert.equal(meta['og:locale:alternate'], item.unpaired ? undefined : zh ? 'en_US' : 'zh_CN');
      assert.equal(meta['og:image:width'], String(card.readUInt32BE(16)));
      assert.equal(meta['og:image:height'], String(card.readUInt32BE(20)));
      assert.ok(meta.description, file);
      for (const prefix of ['og', 'twitter']) {
        assert.equal(meta[`${prefix}:title`], head.match(/<title>(.+)<\/title>/)[1]);
        assert.equal(meta[`${prefix}:description`], meta.description);
        assert.equal(meta[`${prefix}:image`], `${origin}/assets/myrlet-social.png`);
        assert.ok(meta[`${prefix}:image:alt`], file);
      }
      const outline = zh ? '本页内容' : 'On this page';
      assert.ok(html.includes(`<nav class="toc-nav" aria-label="${outline}">`), file);
      assert.ok(html.includes(zh ? '>跳至正文</a>' : '>Skip to content</a>'), file);
    }
  }
  const index = name => readFile(path.join(siteRoot, name), 'utf8');
  const sitemap = await index('sitemap.xml');
  const llms = await index('llms.txt');
  assert.ok(llms.startsWith('# Myrlet\n\n> Self-hosted task broker for coding agents across machines'));
  assert.ok(llms.includes(`(${origin}/llms-full.txt)`));
  const full = await index('llms-full.txt');
  assert.ok(full.startsWith('# Myrlet\n\n## en\n'));
  assert.ok(full.includes('\n## zh-CN\n'));
  const entries = [...full.matchAll(/^---\n\nLanguage: (.+)\nCanonical: (.+)\nSource: (.+)$/gm)];
  assert.deepEqual(entries.map(match => match.slice(1)), sections);
  assert.equal(new Set(guides).size, 22);
  assert.deepEqual([...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)].map(m => m[1]).sort(), [`${origin}/`, ...guides].sort());
  assert.deepEqual([...llms.matchAll(/^- \[.+?\]\(([^)]+)\)/gm)].map(m => m[1]).sort(), guides.sort());
  assert.equal(await index('robots.txt'), `User-agent: *\nAllow: /\nSitemap: ${origin}/sitemap.xml\n`);
});
