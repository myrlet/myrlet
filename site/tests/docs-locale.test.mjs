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
      reference: config.locales?.[name]?.reference || null,
    });
  }
  const locale = locales.get(name);
  const itemsByFile = new Map();
  for (const file of section.order || []) {
    const item = {
      file,
      slug: file === section.indexFile ? 'index' : file.replace(/\.md$/i, '').replace(/\//g, '-'),
    };
    locale.items.push(item);
    itemsByFile.set(file, item);
  }
  const groups =
    Array.isArray(section.groups) && section.groups.length > 0
      ? section.groups
      : [{ title: section.title, files: section.order || [] }];
  for (const group of groups) {
    locale.groups.push({
      title: group.title,
      items: group.files.map((file) => itemsByFile.get(file)),
    });
  }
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

test('every locale publishes the same guide slugs and a start page', { skip }, async () => {
  let reference = null;
  for (const locale of locales.values()) {
    const slugs = new Set();
    for (const item of locale.items) {
      slugs.add(item.slug);
      const file = pageFile(locale, item.slug);
      assert.ok(await pageExists(file), `${locale.name}: missing generated page ${file}`);
    }
    assert.ok(slugs.has('index'), `${locale.name}: no start page (indexFile missing)`);
    if (!reference) reference = slugs;
    else {
      assert.deepEqual(
        [...slugs].sort(),
        [...reference].sort(),
        `${locale.name}: guide slugs must mirror the default locale`
      );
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

test('each guide switches to its exact counterpart in every locale', { skip }, async () => {
  const byLang = new Map([...locales.values()].map((locale) => [locale.htmlLang, locale]));
  for (const locale of locales.values()) {
    for (const item of locale.items) {
      const file = pageFile(locale, item.slug);
      const html = await readPage(file);
      const links = languageLinks(html);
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
      const expected = locale.groups[index].items.map((item) =>
        item.slug === 'index' ? './' : `./${item.slug}`
      );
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
      'docs/architecture/worker-protocol.md',
      'skills/myrlet/references/cli.md',
      'skills/myrlet/SKILL.md',
    ]) {
      assert.ok(paths.includes(required), `${name}: Technical Reference lacks ${required}`);
    }
  }
  const enPaths = locales.get('en').reference.links.map((link) => link.path).sort();
  const zhPaths = locales.get('zh').reference.links.map((link) => link.path).sort();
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

test('the Worker Harness Execution guide is paired and distinguished from the Owner guide', { skip }, async () => {
  for (const locale of locales.values()) {
    const worker = locale.items.find((item) => item.slug === 'worker-harness-execution');
    const owner = locale.items.find((item) => item.slug === 'agent-integration');
    assert.ok(worker, `${locale.name}: Worker Harness Execution guide is not in the guide order`);
    assert.ok(owner, `${locale.name}: Owner Agent guide is not in the guide order`);
    const workerHtml = await readPage(pageFile(locale, worker.slug));
    const ownerHtml = await readPage(pageFile(locale, owner.slug));
    assert.match(
      workerHtml,
      /<h1 id="[^"]*">[^<]*Worker Harness/,
      `${locale.name}: Worker guide title is unclear`
    );
    assert.ok(
      workerHtml.includes('href="./agent-integration"'),
      `${locale.name}: Worker guide does not link to the Owner guide`
    );
    assert.ok(
      ownerHtml.includes('href="./worker-harness-execution"'),
      `${locale.name}: Owner guide does not link to the Worker Harness guide`
    );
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
