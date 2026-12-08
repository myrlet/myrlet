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
    locales.set(name, { ...meta, title: section.title, indexFile: section.indexFile, items: [] });
  }
  const locale = locales.get(name);
  for (const file of section.order || []) {
    locale.items.push({
      file,
      slug: file === section.indexFile ? 'index' : file.replace(/\.md$/i, '').replace(/\//g, '-'),
    });
  }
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

test('the sidebar lists exactly the locale guide order', { skip }, async () => {
  for (const locale of locales.values()) {
    const html = await readPage(pageFile(locale, 'index'));
    const sidebar = html.match(/<aside class="docs-sidebar"[\s\S]*?<\/aside>/)?.[0] || '';
    const hrefs = [...sidebar.matchAll(/class="side-link[^"]*" href="([^"]*)"/g)].map(
      (match) => match[1]
    );
    const expected = locale.items.map((item) => (item.slug === 'index' ? './' : `./${item.slug}`));
    assert.deepEqual(hrefs, expected, `${locale.name}: sidebar order drifted from docs-config.json`);
    assert.match(sidebar, new RegExp(`<div class="side-title">${locale.title}</div>`));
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
    for (const page of index.pages) {
      assert.equal(page.section, locale.title, `${indexFile}: wrong section for ${page.slug}`);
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
