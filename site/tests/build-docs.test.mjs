import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { runInNewContext } from 'node:vm';
import { themeInitScript } from '../docs-builder/chrome.mjs';
import { copyBuilder } from './builder-fixture.mjs';

let root;
let article;
let pageHtml;
before(async () => {
  root = await mkdtemp(path.join(tmpdir(), 'myrlet-docs-'));
  const site = path.join(root, 'site');
  const guides = path.join(root, 'docs/guides');
  const architecture = path.join(root, 'docs/architecture');
  await copyBuilder(root);
  await mkdir(guides, { recursive: true });
  await mkdir(architecture, { recursive: true });
  await writeFile(path.join(architecture, 'context.md'), '# Context fixture\n');
  // The fixture stays single-language; locale-specific behavior is covered by
  // docs-governance.test.mjs and docs-locale.test.mjs.
  await writeFile(
    path.join(site, 'docs-config.json'),
    JSON.stringify({
      githubRepo: 'https://github.com/myrlet/myrlet/blob/main',
      sections: [
        {
          title: 'Guides',
          dir: 'docs/guides',
          recursive: true,
          indexFile: 'getting-started.md',
          order: ['getting-started.md', 'next.md'],
        },
      ],
    })
  );
  await writeFile(path.join(guides, 'getting-started.md'), `# Fixture

1. First
2. Follow up
   - Read the result
     and summary
     1. Check the commit
   - Retry
3. Close

| Name | Command |
| --- | --- |
| CLI | \`myrlet\` |

\`\`\`sh
printf '<sample>'
- keep literal
\`\`\`

[Next](next.md#details) and [contract](../architecture/context.md).
[Titled](next.md#details "Guide title").
[Query](https://example.com/?a=1&b=2).
`);
  await writeFile(path.join(guides, 'next.md'), `# Next\n\n## Details\n\n${'sample '.repeat(4500)}\n\n\`inbox_cursor\` <task-id>`);
  execFileSync(process.execPath, [path.join(site, 'build-docs.mjs')]);
  pageHtml = await readFile(path.join(site, 'docs/index.html'), 'utf8');
  article = pageHtml.match(/<article\b[^>]*>([\s\S]*?)<\/article>/)[1];
});
after(async () => { if (root) await rm(root, { recursive: true, force: true }); });

test('search includes literal identifiers and placeholders beyond the first 30k characters', async () => {
  const { pages } = JSON.parse(await readFile(path.join(root, 'site/docs/search-index.json'), 'utf8'));
  assert.match(pages.find(page => page.slug === 'next').text, /inbox_cursor <task-id>$/);
});

test('ordered siblings and mixed nested lists retain their hierarchy', () => {
  const compact = article.replace(/>\s+</g, '><').replace(/<\/?p>/g, '').trim();
  assert.ok(compact.includes('<ol><li>First</li><li>Follow up<ul><li>Read the result and summary<ol><li>Check the commit</li></ol></li><li>Retry</li></ul></li><li>Close</li></ol>'));
});

test('table headers, rows and inline code survive the build', () => {
  assert.match(article, /<thead><tr><th>Name<\/th><th>Command<\/th><\/tr><\/thead>/);
  assert.match(article, /<tbody><tr><td>CLI<\/td><td><code>myrlet<\/code><\/td><\/tr><\/tbody>/);
});

test('a fenced code block preserves literal Markdown and escapes HTML', () => {
  assert.match(article, /<pre><code>printf '&lt;sample&gt;'\n- keep literal<\/code><\/pre>/);
});

test('published links retain fragments and repository references point to GitHub', () => {
  assert.match(article, /href="\.\/next#details">Next<\/a>/);
  assert.match(article, /href="https:\/\/github\.com\/myrlet\/myrlet\/blob\/main\/docs\/architecture\/context\.md"/);
});

test('internal documentation links use clean URLs and canonical sidebar titles', () => {
  assert.match(pageHtml, /<a class="side-link is-active" href="\.\/" aria-current="page">Fixture<\/a>/);
  assert.match(pageHtml, /<a class="side-link" href="\.\/next">Next<\/a>/);
  assert.doesNotMatch(pageHtml, /href="\.\/[^"]*\.html"/);
});

test('search index and search UI are generated', async () => {
  const index = JSON.parse(
    await readFile(path.join(root, 'site/docs/search-index.json'), 'utf8')
  );
  assert.deepEqual(
    index.pages.map((page) => page.slug).sort(),
    ['index', 'next']
  );

  assert.match(pageHtml, /id="search-open"/);
  assert.match(pageHtml, /id="search-dialog"/);
  assert.match(pageHtml, /src="\.\.\/search\.js" defer/);
});

test('brand mark is inlined once per page and matches the approved asset', async () => {
  const asset = await readFile(
    new URL('../../assets/brand/myrlet-mark-currentcolor.svg', import.meta.url),
    'utf8'
  );
  const paths = asset.match(/<path[^>]+>/g);
  assert.equal(paths.length, 2);
  const landing = await readFile(new URL('../index.html', import.meta.url), 'utf8');

  const missing = await readFile(new URL('../404.html', import.meta.url), 'utf8');
  const component = await readFile(new URL('../../apps/web/src/components/BrandMark.tsx', import.meta.url), 'utf8');
  for (const path of paths) {
    for (const html of [pageHtml, landing, missing]) assert.ok(html.includes(path));
    assert.ok(component.includes(path.match(/\sd="[^"]+"/)[0]));
  }
  for (const html of [pageHtml, landing]) {
    assert.equal((html.match(/<symbol id="myrlet-mark"/g) || []).length, 1);
    assert.match(html, /<symbol id="myrlet-mark" viewBox="0 0 100 100">/);
    assert.match(html, /<svg class="brand-mark[^"]*"[^>]*><use href="#myrlet-mark"><\/use><\/svg>/);
    assert.doesNotMatch(html, /class="brand-mark[^"]*"[^>]*><\/span>/);
  }
});

test('the public site uses one teal accent in both themes', async () => {
  const css = await readFile(new URL('../styles.css', import.meta.url), 'utf8');
  assert.match(css, /--accent: light-dark\(#0f766e, #2dd4bf\);/);
  for (const theme of ['light', 'dark']) {
    assert.ok(css.includes(`:root[data-theme="${theme}"] { color-scheme: ${theme}; }`));
  }
  assert.doesNotMatch(css, /#5b4fcf/);
});

test('landing page links and controls follow the full chapter sequence', async () => {
  const html = await readFile(new URL('../index.html', import.meta.url), 'utf8');
  assert.match(html, /<a class="skip" href="#content">Skip to content<\/a>/);
  assert.match(html, /<main id="content" tabindex="-1">/);
  const chapters = [...html.matchAll(/<section [^>]*id="([^"]+)"[^>]*>/g)];
  const pager = html.match(/<nav class="pager"[^>]*>([\s\S]*?)<\/nav>/);
  assert.ok(pager);
  const buttons = [...pager[1].matchAll(/<a [^>]*href="#([^"]+)"[^>]*>/g)];
  const ids = ['gather', 'native', 'machines', 'away', 'agent-handoff'];
  assert.deepEqual(chapters.map(section => section[1]), ids);
  for (const id of ids.slice(1)) assert.ok(html.includes(`<symbol id="art-${id}"`));
  assert.doesNotMatch(html, /src="assets\/swarm\.js"/, 'reduced motion must not load the animation eagerly');
  const next = [...html.matchAll(/<a class="text-link" href="#([^"]+)"/g)];
  assert.deepEqual(next.map(link => link[1]), ids.slice(1));
  assert.deepEqual(buttons.map(link => link[1]), chapters.map(section => section[1]));
  for (const [tag] of buttons) assert.match(tag, /aria-label="[^"]+"/);
  for (const [tag] of chapters) {
    assert.match(tag, /tabindex="-1"/);
    assert.doesNotMatch(tag, /\bhidden\b/, 'without JavaScript the whole page should be readable');
  }
});

test('landing page offers a direct setup path and all prompt presets', async () => {
  const html = await readFile(new URL('../index.html', import.meta.url), 'utf8');
  function choices(id) {
    const select = html.match(new RegExp(`<select id="${id}"[^>]*>([\\s\\S]*?)</select>`));
    assert.ok(select, `missing ${id} selector`);
    return [...select[1].matchAll(/<option value="([^"]+)"/g)].map(match => match[1]);
  }
  const cover = html.match(/<section id="gather"[\s\S]*?<\/section>/);
  assert.ok(cover);
  assert.match(cover[0], /href="#agent-handoff"/);
  assert.deepEqual(choices('preset'), ['local', 'docker', 'audit', 'skill']);
  assert.match(html, /<pre id="prompt-text">[^<]+getting-started\.md/);
  assert.match(html, /href="\.\/docs\/"/);
  assert.match(html, /href="\.\/docs\/zh\/"/);
  assert.match(html, /<div class="stage" aria-hidden="true">\s*<svg [^>]*><use href="#myrlet-mark"/);
  assert.doesNotMatch(html, /type="range"/);
});

test('README themes and social card reference published artwork', async () => {
  const readme = await readFile(new URL('../../README.md', import.meta.url), 'utf8');
  const html = await readFile(new URL('../index.html', import.meta.url), 'utf8');
  const config = JSON.parse(await readFile(new URL('../docs-config.json', import.meta.url), 'utf8'));
  for (const theme of ['light', 'dark']) {
    const file = `assets/brand/readme-${theme}.png`;
    assert.ok(readme.includes(`media="(prefers-color-scheme: ${theme})" srcset="${file}"`), file);
    await readFile(new URL(`../../${file}`, import.meta.url));
  }
  assert.ok(readme.includes('src="assets/brand/readme-light.png"'), 'Missing README banner fallback');
  const card = await readFile(new URL('../assets/myrlet-social.png', import.meta.url));
  assert.ok(html.includes(`property="og:image" content="${config.siteOrigin}/assets/myrlet-social.png"`));
  assert.ok(html.includes(`property="og:image:width" content="${card.readUInt32BE(16)}"`));
  assert.ok(html.includes(`property="og:image:height" content="${card.readUInt32BE(20)}"`));
});

test('a titled Markdown link keeps the title out of its href', () => {
  assert.match(article, /<a href="\.\/next#details" title="Guide title">Titled<\/a>/);
  assert.doesNotMatch(article, /href="[^"]*Guide title[^"]*"/);
});

test('a URL query string is escaped exactly once', () => {
  assert.match(article, /href="https:\/\/example\.com\/\?a=1&amp;b=2"/);
  assert.doesNotMatch(article, /&amp;amp;/);
});

test('the landing page and guides resolve the same theme before styles load', async () => {
  const landing = await readFile(new URL('../index.html', import.meta.url), 'utf8');
  for (const html of [pageHtml, landing]) {
    assert.match(html, /<meta name="color-scheme" content="light dark">/);
    assert.equal((html.match(/data-theme-choice=/g) || []).length, 3);
    assert.ok(html.includes(themeInitScript));
    assert.ok(html.indexOf(themeInitScript) < html.indexOf('rel="stylesheet"'));
    assert.match(html, /<script src="(?:\.\.\/)?assets\/theme\.js" defer><\/script>/);
  }
  const script = themeInitScript.split('<script>')[1].split('</script>')[0];
  for (const dark of [false, true]) {
    for (const stored of ['light', 'dark', 'system', 'invalid', null]) {
      const dataset = {};
      const colors = [{ content: 'light' }, { content: 'dark' }];
      const document = { documentElement: { dataset }, querySelectorAll: () => colors };
      const localStorage = { getItem(key) {
        if (stored === null) throw new Error('storage disabled');
        return key === 'myrlet.theme' ? stored : null;
      } };
      runInNewContext(script, { document, window: { localStorage, matchMedia: () => ({ matches: dark }) } });
      const preference = ['light', 'dark'].includes(stored) ? stored : 'system';
      const theme = preference === 'system' ? (dark ? 'dark' : 'light') : preference;
      assert.deepEqual(dataset, { theme, themePreference: preference });
      assert.deepEqual(colors.map(c => c.content), [theme, theme]);
    }
  }
});

test('the shared theme control follows the OS only in system mode and syncs other tabs', async () => {
  const script = await readFile(new URL('../assets/theme.js', import.meta.url), 'utf8');
  const dataset = { themePreference: 'system' };
  const events = { addEventListener(key, handler) { this[key] = handler; } };
  const buttons = ['system', 'light', 'dark'].map(themeChoice => ({
    ...events, dataset: { themeChoice }, setAttribute(key, value) { this[key] = value; },
  }));
  const document = {
    documentElement: { dataset }, body: { classList: { contains: () => false } },
    querySelectorAll: () => buttons,
  };
  const media = { ...events, matches: false };
  const storage = new Map();
  const window = { ...events, matchMedia: () => media, localStorage: {
    setItem: (key, value) => storage.set(key, value), getItem: key => storage.get(key),
  } };
  runInNewContext(script, { document, window });
  const pressed = () => buttons.filter(b => b['aria-pressed'] === 'true').map(b => b.dataset.themeChoice);
  assert.deepEqual(pressed(), ['system']);
  media.matches = true;
  media.change();
  assert.equal(dataset.theme, 'dark');
  buttons[1].click();
  assert.equal(storage.get('myrlet.theme'), 'light');
  media.change();
  assert.equal(dataset.theme, 'light');
  assert.deepEqual(pressed(), ['light']);
  storage.clear();
  window.storage({ key: null });
  assert.deepEqual(pressed(), ['system']);
  assert.equal(dataset.theme, 'dark');
});

test('all pages ship the adaptive mark and matching fallback icons', async () => {
  const read = (file) => readFile(new URL(file, import.meta.url));
  const web = await read('../../apps/web/index.html');
  const home = await read('../index.html');
  const missing = await read('../404.html');
  for (const file of ['favicon.svg', 'favicon-16.png', 'favicon-32.png', 'apple-touch-icon-180.png']) {
    const icon = await read(`../assets/${file}`);
    assert.deepEqual(await read(`../../apps/web/public/${file}`), icon);
    assert.ok(web.includes(`href="/${file}"`));
    assert.ok(home.includes(`href="assets/${file}"`));
    assert.ok(missing.includes(`href="/assets/${file}"`));
    assert.ok(pageHtml.includes(`href="../assets/${file}"`));
  }
  assert.deepEqual(await read('../assets/favicon.svg'), await read('../../assets/brand/favicon.svg'));
  for (const [theme, suffix] of [['light', ''], ['dark', '-inverse']]) {
    assert.deepEqual(await read(`../assets/favicon-${theme}.svg`), await read(`../../assets/brand/myrlet-mark${suffix}.svg`));
  }
});

test('landing metadata describes the English home, not a translated guide', async () => {
  const home = await readFile(new URL('../index.html', import.meta.url), 'utf8');
  const { siteOrigin } = JSON.parse(await readFile(new URL('../docs-config.json', import.meta.url), 'utf8'));
  assert.ok(home.includes(`<link rel="canonical" href="${siteOrigin}/">`));
  assert.deepEqual([...home.matchAll(/rel="alternate" hreflang="([^"]+)" href="([^"]+)"/g)].map(m => m.slice(1)),
    [['en', `${siteOrigin}/`], ['x-default', `${siteOrigin}/`]]);
  const app = JSON.parse(home.match(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/)[1]);
  assert.equal(app['@type'], 'SoftwareApplication');
  assert.equal(app.url, `${siteOrigin}/`);
  assert.equal(app.inLanguage, 'en');
  assert.match(await readFile(new URL('../404.html', import.meta.url), 'utf8'), /name="robots" content="noindex"/);
});
